//! Which folders the system asks the user about before an app may read them, for what the app reads
//! without having been told to.
//!
//! Only macOS asks: for the desktop, the documents and the downloads, for iCloud Drive and the drives of
//! other clouds, for the libraries of photos, music and films, for the contacts, the calendars and what
//! other apps keep, and for the disks and shares in `/Volumes`. It asks once for each, when something
//! there is read for the first time, and nobody who only looks at the folder above expects that. An app
//! with Full Disk Access is not asked about.

#[cfg(any(test, target_os = "macos"))]
use std::ffi::OsStr;
#[cfg(any(test, target_os = "macos"))]
use std::path::Component;
use std::path::{Path, PathBuf};

/// Whether the system would ask the user before this app reads `folder` (macOS, without Full Disk
/// Access). It goes by the names in the path, and reads nothing that makes the system ask. It says so
/// of a folder that the user has been asked about already too: the system does not tell. `false` on the
/// other systems. A link in the path is taken for the folder of its name.
///
/// Where Full Disk Access counts it reads a folder of the user's: not for the UI thread.
pub fn asks_before_reading(folder: &Path) -> bool {
    !asked_about(folder).is_empty()
}

/// What the system would ask the user about before this app reads `folder`, each by itself: `folder`, or
/// folders that it is in, the nearest first. Who has said yes to one of them has not said so to another.
/// None where [`asks_before_reading`] is `false`.
pub fn asked_about(folder: &Path) -> Vec<PathBuf> {
    imp::asked_about(folder)
}

/// Whether what searches the whole computer by itself may read `folder`. What macOS asks about there is to
/// be the desktop, the documents, the downloads and iCloud Drive at most, which the user is told of before;
/// for all else it asks about, the app needs Full Disk Access, which `full_access` says that it has
/// ([`has_full_disk_access`]). It goes by the names in the path, and reads nothing. `true` on the other
/// systems.
pub fn may_be_searched(folder: &Path, full_access: bool) -> bool {
    imp::may_be_searched(folder, full_access)
}

/// Whether this app has Full Disk Access (macOS); `true` on the other systems, where nobody asks.
///
/// It reads a folder of the user's: not for the UI thread, and once for many folders.
pub fn has_full_disk_access() -> bool {
    imp::has_full_disk_access()
}

#[cfg(target_os = "macos")]
mod imp {
    use std::path::{Path, PathBuf};
    use std::sync::LazyLock;

    /// The user's own folder by its name, and where it is, should the name be a link.
    static HOMES: LazyLock<Vec<PathBuf>> = LazyLock::new(|| {
        let named = dirs::home_dir();
        let real = named.as_ref().and_then(|home| home.canonicalize().ok());
        let real = real.filter(|real| Some(real) != named.as_ref());
        named.into_iter().chain(real).collect()
    });

    pub(super) fn asked_about(folder: &Path) -> Vec<PathBuf> {
        let mut asked = super::asked_about_by_name(folder, &HOMES);
        if !asked.is_empty() && has_full_disk_access() {
            asked.clear();
        }
        asked
    }

    pub(super) fn may_be_searched(folder: &Path, full_access: bool) -> bool {
        super::may_be_searched_by_name(folder, full_access, &HOMES)
    }

    /// macOS keeps the user's trash from every app without Full Disk Access, and asks nobody about it.
    pub(super) fn has_full_disk_access() -> bool {
        let trash = HOMES.first().map(|home| home.join(".Trash"));
        trash.is_some_and(|trash| std::fs::read_dir(trash).is_ok())
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::path::{Path, PathBuf};

    pub(super) fn asked_about(_folder: &Path) -> Vec<PathBuf> {
        Vec::new()
    }

    pub(super) fn may_be_searched(_folder: &Path, _full_access: bool) -> bool {
        true
    }

    pub(super) fn has_full_disk_access() -> bool {
        true
    }
}

/// The folders in the user's own that macOS asks about.
#[cfg(any(test, target_os = "macos"))]
const ASKED_ABOUT: [&[&str]; 12] = [
    &["Desktop"],
    &["Documents"],
    &["Downloads"],
    &["Library", "Application Support", "AddressBook"],
    &["Library", "Calendars"],
    &["Library", "Containers"],
    &["Library", "Daemon Containers"],
    &["Library", "Group Containers"],
    &["Library", "Mobile Documents"],
    &["Library", "Reminders"],
    &["Movies", "TV"],
    &["Music", "Music"],
];

/// The folder in the user's own that has one for each cloud. macOS asks about each of those, as about
/// each disk in `/Volumes`, and not about the folder that they are in.
#[cfg(any(test, target_os = "macos"))]
const CLOUDS: &[&str] = &["Library", "CloudStorage"];

/// What the names of the libraries end in that macOS asks about wherever they are.
#[cfg(any(test, target_os = "macos"))]
const LIBRARIES: [&str; 3] = ["photoslibrary", "musiclibrary", "tvlibrary"];

/// The names in `path`, without the other place that the volume of `/Users` has.
#[cfg(any(test, target_os = "macos"))]
fn names(path: &Path) -> Vec<&OsStr> {
    const DATA: &[&str] = &["System", "Volumes", "Data"];

    let parts = path.components();
    let names = parts.filter_map(|part| match part {
        Component::Normal(name) => Some(name),
        _ => None,
    });
    let names: Vec<&OsStr> = names.collect();
    below(&names, DATA).map_or_else(|| names.clone(), <[_]>::to_vec)
}

/// What of `path` is below `top`. The disk of a Mac tells no case apart, unless it was made to.
#[cfg(any(test, target_os = "macos"))]
fn below<'a, 'n>(path: &'a [&'n OsStr], top: &[impl AsRef<OsStr>]) -> Option<&'a [&'n OsStr]> {
    let (first, rest) = path.split_at_checked(top.len())?;
    let mut pairs = first.iter().zip(top);
    pairs
        .all(|(name, top)| name.eq_ignore_ascii_case(top))
        .then_some(rest)
}

/// What macOS asks the user whose own folder is each of `homes` about before `folder` is read, the nearest
/// first.
#[cfg(any(test, target_os = "macos"))]
fn asked_about_by_name(folder: &Path, homes: &[PathBuf]) -> Vec<PathBuf> {
    let is = |path: &[&OsStr], top: &[&str]| below(path, top).is_some_and(<[_]>::is_empty);
    let is_one_in =
        |path: &[&OsStr], top: &[&str]| below(path, top).is_some_and(|in_it| in_it.len() == 1);
    let is_library = |name: &OsStr| {
        let end = Path::new(name).extension();
        end.is_some_and(|end| LIBRARIES.iter().any(|one| end.eq_ignore_ascii_case(one)))
    };

    let homes: Vec<_> = homes.iter().map(|home| names(home)).collect();
    let is_asked_about = |folder: &&Path| {
        let folder = names(folder);
        folder.last().is_some_and(|name| is_library(name))
            || is_one_in(&folder, &["Volumes"])
            || homes.iter().any(|home| {
                below(&folder, home).is_some_and(|folder| {
                    is_one_in(folder, CLOUDS) || ASKED_ABOUT.iter().any(|asked| is(folder, asked))
                })
            })
    };
    let asked = folder.ancestors().filter(is_asked_about);
    asked.map(Path::to_path_buf).collect()
}

/// [`may_be_searched`] for the user whose own folder is each of `homes`.
#[cfg(any(test, target_os = "macos"))]
fn may_be_searched_by_name(folder: &Path, full_access: bool, homes: &[PathBuf]) -> bool {
    /// What the user is told of before a search begins, in their own folder.
    const ANNOUNCED: [&[&str]; 4] = [
        &["Desktop"],
        &["Documents"],
        &["Downloads"],
        &["Library", "Mobile Documents"],
    ];

    let homes_names: Vec<_> = homes.iter().map(|home| names(home)).collect();
    let is_announced = |asked: &PathBuf| {
        let asked = names(asked);
        let mut in_homes = homes_names.iter().filter_map(|home| below(&asked, home));
        in_homes.any(|folder| {
            let mut announced = ANNOUNCED.iter().filter_map(|names| below(folder, names));
            announced.any(<[_]>::is_empty)
        })
    };
    full_access || asked_about_by_name(folder, homes).iter().all(is_announced)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/Users/me";

    /// The user's folder is a link to another disk.
    fn homes() -> [PathBuf; 2] {
        [HOME, "/Volumes/Big/me"].map(PathBuf::from)
    }

    fn asked_by_name(folder: &str) -> Vec<PathBuf> {
        asked_about_by_name(Path::new(folder), &homes())
    }

    fn asked(folder: &str) -> bool {
        !asked_by_name(folder).is_empty()
    }

    #[test]
    fn the_folders_that_macos_asks_about_are_known_by_their_names() {
        for folder in [
            "Desktop",
            "Documents",
            "Documents/work/2026",
            "Downloads",
            "Library/Mobile Documents",
            "Library/Mobile Documents/com~apple~CloudDocs/a",
            "Library/CloudStorage/Dropbox",
            "Library/Containers/com.example.app",
            "Library/Group Containers",
            "Library/Application Support/AddressBook",
            "Library/Calendars",
            "Music/Music",
            "Pictures/Photos Library.photoslibrary",
            "Pictures/old/Trip.photoslibrary/originals",
        ] {
            assert!(asked(&format!("{HOME}/{folder}")), "{folder}");
        }
        // The disk of a Mac tells no case apart, and has the homes under another path too.
        assert!(asked("/users/Me/documents"));
        assert!(asked("/System/Volumes/Data/Users/me/Documents/a"));
        // Each disk and each share is asked about by itself.
        assert!(asked("/Volumes/STICK"));
        assert!(asked("/Volumes/STICK/a"));
    }

    #[test]
    fn what_is_above_or_beside_them_is_read_without_a_question() {
        for folder in [
            "/",
            "/Volumes",
            "/Users",
            HOME,
            "/Users/me/Library",
            "/Users/me/Library/Application Support",
            "/Users/me/Library/Caches",
            "/Users/me/Music",
            "/Users/me/Pictures",
            "/Users/me/Documents old",
            "/Users/me/work/Documents",
            "/Applications",
            "/System/Volumes/Data",
        ] {
            assert!(!asked(folder), "{folder}");
        }
    }

    /// Who has opened one of them was asked about that one alone.
    #[test]
    fn each_question_is_for_one_folder() {
        for (folder, about) in [
            ("/Users/me/Documents/work/2026", vec!["/Users/me/Documents"]),
            ("/Users/me/Library/CloudStorage", vec![]),
            (
                "/Users/me/Library/CloudStorage/Dropbox/a",
                vec!["/Users/me/Library/CloudStorage/Dropbox"],
            ),
            (
                "/users/me/library/cloudstorage/OneDrive-Personal",
                vec!["/users/me/library/cloudstorage/OneDrive-Personal"],
            ),
            ("/Volumes/STICK/a/b", vec!["/Volumes/STICK"]),
            (
                "/System/Volumes/Data/Users/me/Downloads/a",
                vec!["/System/Volumes/Data/Users/me/Downloads"],
            ),
            (
                "/Volumes/Big/me/Documents/a",
                vec!["/Volumes/Big/me/Documents", "/Volumes/Big"],
            ),
            // A library is asked about in a folder that was asked about too.
            (
                "/Volumes/STICK/old/Trip.photoslibrary/originals",
                vec!["/Volumes/STICK/old/Trip.photoslibrary", "/Volumes/STICK"],
            ),
        ] {
            let about: Vec<_> = about.iter().map(Path::new).collect();
            assert_eq!(asked_by_name(folder), about, "{folder}");
        }
    }

    #[test]
    fn only_the_four_announced_folders_are_asked_about() {
        let may =
            |folder: &str, full: bool| may_be_searched_by_name(Path::new(folder), full, &homes());
        for folder in [
            "/Users/me",
            "/Users/me/work",
            "/Users/me/Library",
            "/Users/me/Desktop",
            "/Users/me/Documents/work/2026",
            "/users/Me/downloads",
            "/Users/me/Library/Mobile Documents",
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/a",
            "/System/Volumes/Data/Users/me/Documents/a",
            "/Applications",
            "/Users/me/Library/CloudStorage",
        ] {
            assert!(may(folder, false), "{folder}");
            assert!(may(folder, true), "{folder}");
        }
        for folder in [
            "/Users/me/Library/CloudStorage/Dropbox",
            "/Users/me/Library/CloudStorage/GoogleDrive-me/My Drive",
            "/Users/me/Library/Containers/com.example.app",
            "/Users/me/Library/Calendars",
            "/Users/me/Music/Music",
            "/Users/me/Movies/TV/Media",
            "/Users/me/Pictures/Photos Library.photoslibrary",
            // Who reads the documents has not been told of the photos in them.
            "/Users/me/Documents/Trip.photoslibrary/originals",
            "/Volumes/STICK",
            "/Volumes/STICK/a",
            // The documents are on a disk that is asked about too.
            "/Volumes/Big/me/Documents",
        ] {
            assert!(!may(folder, false), "{folder}");
            assert!(may(folder, true), "{folder}");
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn no_other_system_keeps_anything_from_a_search() {
        assert!(may_be_searched(Path::new("/Volumes/STICK"), false));
        assert!(has_full_disk_access());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn no_other_system_asks() {
        let home = std::env::temp_dir();
        assert!(!asks_before_reading(&home.join("Documents")));
        assert!(!asks_before_reading(Path::new("/Volumes/STICK")));
        assert_eq!(
            asked_about(Path::new("/Volumes/STICK")),
            Vec::<PathBuf>::new()
        );
    }
}
