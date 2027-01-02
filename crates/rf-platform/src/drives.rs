//! The drives as the system lists them ([`listed_roots`]), for who is not to be held up by one that hangs.

use std::path::Path;

use rf_core::VPath;

use crate::volume::{MountedRoot, RootKind};

/// The top folder of a drive or mounted volume that nobody has looked at yet.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ListedRoot {
    pub path: VPath,
    pub kind: RootKind,
}

/// The drives and mounted volumes that [`mounted_roots`](crate::mounted_roots) looks at, in the same order
/// and without `/`. None of them is asked anything, so that none that hangs can hold this up.
///
/// So there are some that cannot be read: a reader without a card, and a server that is switched off.
pub fn listed_roots() -> Vec<ListedRoot> {
    imp::listed_roots()
}

/// Whether the drive or volume with the top folder `root` is a folder of a server, which is asked nothing
/// for that.
///
/// Windows does not say that it never opens the drive to tell. So this counts as something that may hang.
pub fn is_on_server(root: &Path) -> bool {
    imp::is_on_server(root)
}

/// Those of `listed` ([`listed_roots`]) that are not among `found`, what
/// [`mounted_roots`](crate::mounted_roots) gave after that. No drive is asked anything for it.
///
/// A disk that was just put in may be one of them for a moment: its letter is there before its file
/// system can be read, and it is worth another look soon. Others stay: a reader without a card, a server
/// that is switched off, and on Linux a volume that is mounted in a second place too. So not for ever.
pub fn unread(listed: &[ListedRoot], found: &[MountedRoot]) -> Vec<ListedRoot> {
    let is_found = |place: &ListedRoot| found.iter().any(|root| root.path == place.path);
    let unread = listed.iter().filter(|place| !is_found(place));
    unread.cloned().collect()
}

/// The folders that the folders of servers are mounted on. None of them is asked anything.
#[cfg(unix)]
pub(crate) fn on_servers() -> Vec<std::path::PathBuf> {
    imp::on_servers()
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "the list of the drives needs FFI")]

    use std::path::Path;

    use rf_core::VPath;
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows::core::PCWSTR;

    use super::ListedRoot;
    use crate::volume::RootKind;
    use crate::win_util::{Quiet, wide};

    /// From `GetDriveTypeW`; kept here so that the feature module that defines it is not needed.
    const DRIVE_REMOTE: u32 = 4;

    pub(super) fn listed_roots() -> Vec<ListedRoot> {
        // SAFETY: it only asks for a number: a bit for each letter that is in use, from `A` on.
        let letters = unsafe { GetLogicalDrives() };
        ('A'..='Z')
            .zip(0..)
            .filter(|(_, bit)| letters >> bit & 1 == 1)
            .filter_map(|(letter, _)| {
                Some(ListedRoot {
                    path: VPath::local(format!("{letter}:\\")).ok()?,
                    kind: RootKind::Letter(letter),
                })
            })
            .collect()
    }

    pub(super) fn is_on_server(root: &Path) -> bool {
        let _quiet = Quiet::new();
        let root = wide(root.as_os_str());
        // SAFETY: `root` is NUL-terminated and outlives the call.
        unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_REMOTE }
    }
}

#[cfg(unix)]
mod imp {
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    use rf_core::VPath;

    use super::ListedRoot;
    use crate::volume::RootKind;

    /// The folders that volumes are mounted in, and how many levels below each.
    #[cfg(target_os = "macos")]
    const MOUNT_FOLDERS: &[(&str, usize)] = &[("/Volumes", 1)];
    #[cfg(not(target_os = "macos"))]
    const MOUNT_FOLDERS: &[(&str, usize)] = &[("/media", 2), ("/run/media", 2), ("/mnt", 1)];

    /// The folder of each that is mounted, and what from.
    fn mounted() -> Vec<(PathBuf, String)> {
        #[cfg(target_os = "linux")]
        let all = crate::mount::all_mounted()
            .into_iter()
            .map(|mount| (mount.at, mount.source))
            .collect();
        #[cfg(target_os = "macos")]
        let all = crate::mount::all_mounted();
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let all = Vec::new();
        all
    }

    pub(super) fn listed_roots() -> Vec<ListedRoot> {
        let all: Vec<PathBuf> = mounted().into_iter().map(|(at, _)| at).collect();
        let folders = MOUNT_FOLDERS.iter();
        folders
            .flat_map(|(base, depth)| roots_in(Path::new(base), *depth, &all))
            .collect()
    }

    /// Those of `all` that are `depth` levels below `base`, by path, without those whose names start with a
    /// dot: they are the system's own.
    pub(super) fn roots_in(base: &Path, depth: usize, all: &[PathBuf]) -> Vec<ListedRoot> {
        let is_root = |at: &&PathBuf| {
            at.strip_prefix(base).is_ok_and(|way| {
                let mut names = way.iter().map(OsStr::as_encoded_bytes);
                names.clone().count() == depth && names.all(|name| !name.starts_with(b"."))
            })
        };
        let mut found: Vec<&PathBuf> = all.iter().filter(is_root).collect();
        found.sort();
        // One may be mounted over another.
        found.dedup();
        let roots = found.into_iter().filter_map(|at| {
            Some(ListedRoot {
                path: VPath::local(at).ok()?,
                kind: RootKind::Volume(at.file_name()?.to_owned()),
            })
        });
        roots.collect()
    }

    pub(super) fn on_servers() -> Vec<PathBuf> {
        let all = mounted().into_iter();
        all.filter(|(_, source)| crate::disk::server_of(source).is_some())
            .map(|(at, _)| at)
            .collect()
    }

    pub(super) fn is_on_server(root: &Path) -> bool {
        // The last of those on one folder is the one that shows.
        let all = mounted().into_iter().rev();
        let source = all.filter(|(at, _)| at == root).map(|(_, source)| source);
        source
            .take(1)
            .any(|source| crate::disk::server_of(&source).is_some())
    }
}

#[cfg(not(any(windows, unix)))]
mod imp {
    use std::path::Path;

    use super::ListedRoot;

    pub(super) fn listed_roots() -> Vec<ListedRoot> {
        Vec::new()
    }

    pub(super) fn is_on_server(_root: &Path) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn what_is_mounted_where_volumes_are_is_listed() {
        use std::path::PathBuf;

        let all: Vec<PathBuf> = [
            "/",
            "/run",
            "/run/media/me/stick",
            "/run/media/me/card",
            "/run/media/me/card",
            "/run/media/me/card/inner",
            "/run/media/me/.own",
            "/run/media/me",
            "/run/mediator/me/other",
        ]
        .map(PathBuf::from)
        .into();
        let found = imp::roots_in(Path::new("/run/media"), 2, &all);
        let kinds: Vec<&RootKind> = found.iter().map(|root| &root.kind).collect();
        let named = |name: &str| RootKind::Volume(name.into());
        assert_eq!(kinds, [&named("card"), &named("stick")]);
        assert_eq!(
            found[0].path,
            VPath::local("/run/media/me/card").expect("a path")
        );
    }

    #[test]
    fn what_is_listed_and_not_found_is_told() {
        let root = if cfg!(windows) { r"Q:\" } else { "/" };
        let path = |name: &str| VPath::local(Path::new(root).join(name)).expect("a path");
        let listed = ["card", "disk", "stick"].map(|name| ListedRoot {
            path: path(name),
            kind: RootKind::Volume(name.into()),
        });
        let found = |name: &str| MountedRoot {
            path: path(name),
            kind: RootKind::Volume(name.into()),
            ejects: None,
        };
        // `/` is among what is found, and never among what is listed.
        let disk = [found(""), found("disk")];
        assert_eq!(
            unread(&listed, &disk),
            [listed[0].clone(), listed[2].clone()]
        );
        let all = ["", "card", "disk", "stick"].map(found);
        assert_eq!(unread(&listed, &all), []);
        assert_eq!(unread(&listed, &[]), listed);
    }

    /// On Linux a folder may be a volume of its own, as `mounted_roots` has it, without being mounted.
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn all_that_can_be_read_is_listed() {
        let listed: Vec<VPath> = listed_roots().into_iter().map(|root| root.path).collect();
        for root in crate::mounted_roots() {
            assert!(root.kind == RootKind::System || listed.contains(&root.path));
        }
    }

    #[test]
    fn the_disk_of_the_system_is_no_server() {
        let root = Path::new(if cfg!(windows) { r"C:\" } else { "/" });
        assert!(!is_on_server(root));
        assert!(!is_on_server(&root.join("nowhere").join("at all")));
    }
}
