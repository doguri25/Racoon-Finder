//! The folders that a search of whole drives leaves out: the system's own, and the trash.

use std::path::PathBuf;

use rf_core::VPath;

/// The folders of the system and of the programs that are installed for everyone, whether they are
/// there or not; on macOS also the user's own `Library`, where the apps keep what is theirs. None of
/// them is in another.
///
/// Windows asks the shell where its folders are (`SHGetKnownFolderPath`).
pub fn system_folders() -> Vec<VPath> {
    local(imp::system_folders())
}

/// The trash folders in the user's own folder: `~/.Trash` on macOS, and `$XDG_DATA_HOME/Trash` on Linux
/// (by default `~/.local/share/Trash`). The ones that each drive has in its top folder are not among
/// them, so on Windows there is none: those have the same names everywhere.
pub fn trash_folders() -> Vec<VPath> {
    local(imp::trash_folder().into_iter().collect())
}

fn local(folders: Vec<PathBuf>) -> Vec<VPath> {
    let folders = folders.into_iter();
    folders.filter_map(|it| VPath::local(it).ok()).collect()
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "SHGetKnownFolderPath FFI")]

    use std::ffi::{OsString, c_void};
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_Windows,
        KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath,
    };
    use windows::core::GUID;

    pub(super) fn system_folders() -> Vec<PathBuf> {
        let mut folders: Vec<PathBuf> = [
            FOLDERID_Windows,
            FOLDERID_ProgramFiles,
            FOLDERID_ProgramFilesX86,
            FOLDERID_ProgramData,
        ]
        .iter()
        .filter_map(known)
        .collect();
        // A program of 32 bits is given one folder for both.
        folders.dedup();
        folders
    }

    pub(super) fn trash_folder() -> Option<PathBuf> {
        None
    }

    fn known(folder: &GUID) -> Option<PathBuf> {
        // SAFETY: `folder` is a live GUID, and no token means the user who runs the app.
        let path = unsafe { SHGetKnownFolderPath(folder, KF_FLAG_DONT_VERIFY, None) }.ok()?;
        // SAFETY: on success `path` is a NUL-terminated string that the shell allocated.
        let found = PathBuf::from(OsString::from_wide(unsafe { path.as_wide() }));
        // SAFETY: the shell allocated `path` with `CoTaskMemAlloc`, and it is freed only here.
        unsafe { CoTaskMemFree(Some(path.0.cast::<c_void>().cast_const())) };
        Some(found)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::path::PathBuf;

    pub(super) fn system_folders() -> Vec<PathBuf> {
        let own = dirs::home_dir().map(|home| home.join("Library"));
        let folders = [
            "/System", "/Library", "/bin", "/cores", "/dev", "/opt", "/private", "/sbin", "/usr",
        ];
        folders.into_iter().map(PathBuf::from).chain(own).collect()
    }

    pub(super) fn trash_folder() -> Option<PathBuf> {
        dirs::home_dir().map(|home| home.join(".Trash"))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::path::PathBuf;

    pub(super) fn system_folders() -> Vec<PathBuf> {
        let folders = [
            "/bin", "/boot", "/dev", "/etc", "/lib", "/lib32", "/lib64", "/libx32", "/opt",
            "/proc", "/run", "/sbin", "/snap", "/sys", "/usr", "/var",
        ];
        folders.into_iter().map(PathBuf::from).collect()
    }

    pub(super) fn trash_folder() -> Option<PathBuf> {
        dirs::data_dir().map(|data| data.join("Trash"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folders_of_the_system_are_beside_one_another_and_hold_no_home() {
        let folders = system_folders();
        assert!(folders.len() > 2, "{folders:?}");
        for (at, folder) in folders.iter().enumerate() {
            let others = folders.iter().enumerate().filter(|(other, _)| *other != at);
            let mut others = others.map(|(_, other)| other);
            assert!(!others.any(|other| folder.starts_with(other)), "{folder}");
        }
        // The home of the one who runs the tests may be anywhere on Linux (`/var/lib/…`).
        if cfg!(not(target_os = "linux"))
            && let Some(home) = crate::known_folder(crate::KnownFolder::Home)
        {
            assert!(!folders.iter().any(|folder| home.starts_with(folder)));
        }
    }

    #[test]
    fn the_trash_in_the_users_folder_is_the_one_that_is_used() {
        let trash = trash_folders();
        assert_eq!(trash.len(), usize::from(cfg!(unix)));
        let name = if cfg!(target_os = "macos") {
            ".Trash"
        } else {
            "Trash"
        };
        assert!(trash.iter().all(|it| it.file_name().unwrap() == name));
    }
}
