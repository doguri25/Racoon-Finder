//! App identity constants. This is the only file that spells the product name,
//! so a rename (PRD Q1) is a one-file change.
//!
//! PRD Q1 settled the spelling on 2026-12-12. The names the app had up to 0.7.1 are kept below as
//! `EARLIER_*`, read only to find an earlier install: to move its data to the current names and
//! to remove what it leaves behind. Nothing is ever made under them. The repository kept its name.

/// Human-readable product name shown in window titles, dialogs and installers.
pub const DISPLAY_NAME: &str = "Raccoon Finder";

/// Folder name under the per-user data directory (PRD INST-03).
pub const DATA_DIR_NAME: &str = "RaccoonFinder";

/// Reverse-DNS bundle identifier.
pub const BUNDLE_ID: &str = "io.github.doguri25.RaccoonFinder";

/// The Windows `AppUserModelID` of the app (PRD INST-01): the Start menu shortcut the installer
/// makes carries it, and an installed app's notifications go out under it, so that they show
/// the app's name and icon. The same value as [`BUNDLE_ID`], under the name Windows gives it.
pub const AUMID: &str = "io.github.doguri25.RaccoonFinder";

/// The GitHub repository (`owner/name`) whose releases the app checks for updates (PRD 4.3). It
/// kept its name when PRD Q1 settled the app's spelling.
pub const REPOSITORY: &str = "doguri25/Racoon-Finder";

/// The name of the mutex an installed copy of the app holds on Windows for as long as its
/// process runs (PRD 4.3). The Windows installer waits for it to go before it replaces the app's
/// files during an update. Session-local: no `Global\` or `Local\` prefix.
pub const RUNNING_MUTEX: &str = "io.github.doguri25.RaccoonFinder.running";

/// What the names of all the app's secrets begin with in the system's secure store: [`BUNDLE_ID`] and
/// a dot. The clean removal finds them by it, so none is stored under another name. Those of the AI
/// keys go on with `ai.`, those of the servers with `remote.`.
pub const SECRET_PREFIX: &str = "io.github.doguri25.RaccoonFinder.";

/// Custom URL scheme registered by the app (PRD MACX-02).
pub const URL_SCHEME: &str = "raccoonfinder";

/// Prefix of every temporary file or folder the app creates.
pub const TEMP_PREFIX: &str = "RaccoonFinder-";

/// Name of the marker file that switches the app into portable mode (PRD INST-06).
pub const PORTABLE_MARKER: &str = "portable";

/// Folder next to the executable that holds all data in portable mode (PRD INST-06).
pub const PORTABLE_DATA_DIR: &str = "data";

/// Name of the empty marker file the Linux `install.sh` puts beside the executable it installs
/// (PRD 4.3): the update knows an installed copy by it, which the new version's `install.sh`
/// can replace.
pub const INSTALLED_MARKER: &str = "installed";

/// Crate version, shared by every workspace member.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// [`DISPLAY_NAME`] up to 0.7.1. Its executable was named after it as the current one is (lower
/// case, `-` for the space). Read only to remove what an earlier install leaves behind (the
/// Windows installer's program and shortcuts).
pub const EARLIER_DISPLAY_NAME: &str = "Racoon Finder";

/// [`DATA_DIR_NAME`] up to 0.7.1. Read only to move an earlier install's data folders to the
/// current names (`AppPaths::earlier_places`) and to find its program (Linux `install.sh`).
pub const EARLIER_DATA_DIR_NAME: &str = "RacoonFinder";

/// [`BUNDLE_ID`] up to 0.7.1. Read only to move an earlier install's macOS folders and
/// preferences file to the current names (`AppPaths::earlier_places`).
pub const EARLIER_BUNDLE_ID: &str = "io.github.doguri25.RacoonFinder";

/// [`RUNNING_MUTEX`] up to 0.7.1, which an installed earlier copy holds while it runs. Read only
/// by the Windows installer, which waits for it to go as it waits for the current one.
pub const EARLIER_RUNNING_MUTEX: &str = "io.github.doguri25.RacoonFinder.running";

/// [`TEMP_PREFIX`] up to 0.7.1. Read only by the clean removal, which deletes an earlier copy's
/// temporary files and folders with the app's own.
pub const EARLIER_TEMP_PREFIX: &str = "RacoonFinder-";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_id_is_the_bundle_id() {
        assert_eq!(AUMID, BUNDLE_ID);
    }

    /// The installer finds the running app by this name: the app's own, in the session's
    /// namespace (a backslash would name another namespace, or be refused).
    #[test]
    fn the_running_mutex_is_named_after_the_bundle_id() {
        assert_ne!(RUNNING_MUTEX, "");
        assert!(!RUNNING_MUTEX.contains('\\'));
        assert!(RUNNING_MUTEX.starts_with(BUNDLE_ID));
        assert!(RUNNING_MUTEX.len() > BUNDLE_ID.len());
    }

    /// With the dot, another program whose id only begins with the app's keeps its secrets.
    #[test]
    fn the_secrets_are_named_after_the_bundle_id_and_a_dot() {
        assert_eq!(SECRET_PREFIX, format!("{BUNDLE_ID}."));
    }

    /// The earlier names are the current ones as they were spelled: each pair differs, and they
    /// are made from each other as the current ones are.
    #[test]
    fn the_earlier_names_follow_the_current_ones() {
        for (earlier, current) in [
            (EARLIER_DISPLAY_NAME, DISPLAY_NAME),
            (EARLIER_DATA_DIR_NAME, DATA_DIR_NAME),
            (EARLIER_BUNDLE_ID, BUNDLE_ID),
            (EARLIER_RUNNING_MUTEX, RUNNING_MUTEX),
            (EARLIER_TEMP_PREFIX, TEMP_PREFIX),
        ] {
            assert_ne!(earlier, current);
        }
        assert_eq!(
            EARLIER_RUNNING_MUTEX.strip_prefix(EARLIER_BUNDLE_ID),
            RUNNING_MUTEX.strip_prefix(BUNDLE_ID)
        );
        assert_eq!(EARLIER_DATA_DIR_NAME, EARLIER_DISPLAY_NAME.replace(' ', ""));
        assert_eq!(DATA_DIR_NAME, DISPLAY_NAME.replace(' ', ""));
        assert!(EARLIER_BUNDLE_ID.ends_with(&format!(".{EARLIER_DATA_DIR_NAME}")));
        assert!(BUNDLE_ID.ends_with(&format!(".{DATA_DIR_NAME}")));
        assert_eq!(EARLIER_TEMP_PREFIX, format!("{EARLIER_DATA_DIR_NAME}-"));
        assert_eq!(TEMP_PREFIX, format!("{DATA_DIR_NAME}-"));
    }
}
