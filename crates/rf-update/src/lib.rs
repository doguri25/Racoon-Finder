//! Updates (PRD 4.3, SEC-02, PRIV-02): is there a newer release, may it be installed, and its
//! package, downloaded and checked.
//!
//! - [`check`] reads the repository's releases on GitHub and picks the [`newest`] one above the
//!   running version. When that release has a signed list of its files (`update.json` and
//!   `update.json.sig`), the list must be signed with [`PUBLIC_KEY`] and be for the release's
//!   own version: only then is the release [`Signed::Verified`], which is what a one-step install
//!   needs. Without the list it is [`Signed::Unsigned`]; with a bad one, [`Signed::Invalid`].
//!   Either way the app only tells people about it and opens its page.
//! - [`fetch_file`] downloads one file of a verified list and checks its size and SHA-256.
//! - [`package_for`] names the file this copy of the app installs from.
//! - [`Manifest::of_files`] and [`Manifest::to_json`] write a release's list, as the release job
//!   does before it signs it (`examples/update-list.rs`).
//!
//! The network is [`Fetch`]: the app passes [`Curl`], the system's curl; tests pass a fake that
//! serves bytes from a map. This crate has no UI; the app calls it on a worker thread.

mod error;
mod fetch;
mod manifest;
mod release;
mod version;

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use rf_core::identity::{DATA_DIR_NAME, REPOSITORY};
use sha2::{Digest, Sha256};

pub use error::UpdateError;
pub use fetch::{Curl, Fetch, curl_args};
pub use manifest::{Entry, MANIFEST_NAME, Manifest, PUBLIC_KEY, SIGNATURE_NAME};
pub use release::{Asset, Release, newest, parse_releases};
pub use version::Version;

/// The release list may be up to 4 MiB. Twenty releases with their notes and GitHub's fields
/// come to well under 1 MiB today; the room is for later notes, which a client already shipped
/// must still be able to read.
const RELEASES_MAX: u64 = 4 << 20;

/// The signed list may be up to 64 KiB.
const MANIFEST_MAX: u64 = 64 << 10;

/// Its signature may be up to 1 KiB (it is 64 bytes).
const SIGNATURE_MAX: u64 = 1 << 10;

/// The address of the repository's latest 20 releases in GitHub's REST API.
pub fn releases_url() -> String {
    format!("https://api.github.com/repos/{REPOSITORY}/releases?per_page=20")
}

/// A release above the running version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub release: Release,
    pub signed: Signed,
}

/// What stands behind a release's files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signed {
    /// A signed list for the release's version, signed with the update key: the files may be
    /// downloaded with [`fetch_file`] and installed.
    Verified(Manifest),
    /// The release has no signed list (it was published without the signing key).
    Unsigned,
    /// The signed list could not be downloaded, its signature is wrong, or it is for another
    /// version than the release's or for one not above the running version.
    Invalid(UpdateError),
}

/// The newest release above `current`, and whether its files may be installed, checked against
/// the update key [`PUBLIC_KEY`]. `Ok(None)` when there is none. An error is the release list's
/// own (no network, no curl, or an answer that is not GitHub's list), or
/// [`UpdateError::Stopped`] when any of the check's transfers was stopped.
pub fn check(fetch: &dyn Fetch, current: Version) -> Result<Option<Found>, UpdateError> {
    check_with_key(fetch, current, &PUBLIC_KEY)
}

/// [`check`], against the public key `key` (tests use a key of their own).
pub fn check_with_key(
    fetch: &dyn Fetch,
    current: Version,
    key: &[u8; 32],
) -> Result<Option<Found>, UpdateError> {
    let list = fetch.get(&releases_url(), RELEASES_MAX)?;
    let releases = parse_releases(&list)?;
    let Some(release) = newest(&releases, current) else {
        return Ok(None);
    };
    let signed = match (release.asset(MANIFEST_NAME), release.asset(SIGNATURE_NAME)) {
        (Some(list), Some(sig)) => match verified(fetch, release, list, sig, current, key) {
            Ok(manifest) => Signed::Verified(manifest),
            // A stop is the app quitting, not a list that fails its check.
            Err(UpdateError::Stopped) => return Err(UpdateError::Stopped),
            Err(e) => Signed::Invalid(e),
        },
        _ => Signed::Unsigned,
    };
    Ok(Some(Found {
        release: release.clone(),
        signed,
    }))
}

/// The release's signed list, if its signature is `key`'s and it is for the release's version,
/// which is above `current`.
fn verified(
    fetch: &dyn Fetch,
    release: &Release,
    list: &Asset,
    sig: &Asset,
    current: Version,
    key: &[u8; 32],
) -> Result<Manifest, UpdateError> {
    let json = fetch.get(&list.url, MANIFEST_MAX)?;
    let sig = fetch.get(&sig.url, SIGNATURE_MAX)?;
    let manifest = Manifest::verified(&json, &sig, key)?;
    if manifest.version <= current {
        return Err(UpdateError::Version(format!(
            "the signed list is for {}, not above the running {current}",
            manifest.version
        )));
    }
    if manifest.version != release.version {
        return Err(UpdateError::Version(format!(
            "the signed list is for {}, the release is {}",
            manifest.version, release.tag
        )));
    }
    Ok(manifest)
}

/// Downloads `release`'s file `entry` into the folder `dir` and returns its path, once its size
/// and SHA-256 are the ones `entry` gives. When they are not, or the download fails, the file is
/// removed. A name that is not a plain file name (a path separator, `..`, a drive or stream
/// `:`, a Windows device name) is refused before anything is downloaded.
///
/// `dir` must be a fresh folder that only this user can write: the download would follow a
/// link someone put at the file's place, and the file must not change between its check and its
/// use.
pub fn fetch_file(
    fetch: &dyn Fetch,
    release: &Release,
    entry: &Entry,
    dir: &Path,
) -> Result<PathBuf, UpdateError> {
    if !is_plain_name(&entry.name) {
        return Err(UpdateError::Format(format!(
            "the signed list names {:?}, which is not a plain file name",
            entry.name
        )));
    }
    let asset = release.asset(&entry.name).ok_or_else(|| {
        UpdateError::Format(format!(
            "release {} has no file {:?}",
            release.tag, entry.name
        ))
    })?;
    let path = dir.join(&entry.name);
    let fetched = fetch
        .save(&asset.url, &path, entry.size)
        .and_then(|()| matches_entry(&path, entry));
    if let Err(e) = fetched {
        let _ = fs::remove_file(&path);
        return Err(e);
    }
    Ok(path)
}

/// Whether `name` is a file name and nothing more, on every system (a signed list is the same for
/// all of them): not empty, no path separator, no `..`, no drive or stream `:`, no NUL, and not
/// a Windows device name.
pub(crate) fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && !name.contains("..")
        && !name.contains(['/', '\\', ':', '\0'])
        && !is_device_name(name)
}

/// `CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9` and `LPT1`-`LPT9`, in any case and with any
/// extension (`nul.txt`): on Windows these name a device, not a file in the folder.
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let stem = stem.to_ascii_uppercase();
    matches!(
        stem.as_bytes(),
        b"CON"
            | b"PRN"
            | b"AUX"
            | b"NUL"
            | [b'C', b'O', b'M', b'1'..=b'9']
            | [b'L', b'P', b'T', b'1'..=b'9']
    )
}

/// Whether the file at `path` has `entry`'s size and SHA-256.
fn matches_entry(path: &Path, entry: &Entry) -> Result<(), UpdateError> {
    let (size, sha256) = size_and_sha256(path, entry.size)?;
    if size != entry.size {
        return Err(UpdateError::Mismatch(format!(
            "{} has {}{size} bytes, the signed list {}",
            entry.name,
            if size > entry.size { "over " } else { "" },
            entry.size
        )));
    }
    if sha256 != entry.sha256 {
        return Err(UpdateError::Mismatch(format!(
            "{} has another SHA-256 than the signed list's",
            entry.name
        )));
    }
    Ok(())
}

/// The size of the file at `path` and the SHA-256 of its bytes, read to its end. The reading
/// stops once the file has more than `max` bytes: the size is then over `max`, and the hash is
/// not the file's.
pub(crate) fn size_and_sha256(path: &Path, max: u64) -> Result<(u64, [u8; 32]), UpdateError> {
    let io_error = |e: io::Error| UpdateError::Io(format!("{}: {e}", path.display()));
    let mut file = File::open(path).map_err(io_error)?;
    let mut hasher = Sha256::new();
    let mut size: u64 = 0;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(io_error(e)),
        };
        size += read as u64;
        if size > max {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let mut sha256 = [0; 32];
    sha256.copy_from_slice(&hasher.finalize());
    Ok((size, sha256))
}

/// A build of the app that installs itself from a package of a release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// Windows on x64, from the installer.
    WindowsX64,
    /// Windows on ARM64, from the installer.
    WindowsArm64,
    /// macOS on Apple silicon, from the disk image.
    MacArm64,
    /// Linux on x64, from the tar.gz.
    LinuxX64,
}

impl Target {
    /// The running build's target, if it is one of them.
    pub fn current() -> Option<Target> {
        if cfg!(all(windows, target_arch = "x86_64")) {
            Some(Target::WindowsX64)
        } else if cfg!(all(windows, target_arch = "aarch64")) {
            Some(Target::WindowsArm64)
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Some(Target::MacArm64)
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some(Target::LinuxX64)
        } else {
            None
        }
    }
}

/// The name of the release file that `target` installs `version` from, as the release job
/// names it.
pub fn package_for(target: Target, version: &Version) -> Option<String> {
    Some(match target {
        Target::WindowsX64 => format!("{DATA_DIR_NAME}-setup-{version}-windows-x64.exe"),
        Target::WindowsArm64 => format!("{DATA_DIR_NAME}-setup-{version}-windows-arm64.exe"),
        Target::MacArm64 => format!("{DATA_DIR_NAME}-demo-{version}-macos-arm64.dmg"),
        Target::LinuxX64 => format!("{DATA_DIR_NAME}-demo-linux-x64.tar.gz"),
    })
}

#[cfg(test)]
mod tests {
    use super::is_plain_name;

    #[test]
    fn plain_names_are_file_names_on_every_system() {
        for name in [
            "package.tar.gz",
            "update.json",
            "console.txt",
            "nullable.dmg",
            "COM0",
            "com10",
            "LPT",
            "auxiliary",
            "a.con",
        ] {
            assert!(is_plain_name(name), "{name:?}");
        }
        for name in [
            "",
            ".",
            "..",
            "a..b",
            "../x",
            "a/b",
            "a\\b",
            "C:x",
            "a\0b",
            "CON",
            "con",
            "Nul.txt",
            "aux.tar.gz",
            "PRN",
            "COM1",
            "com9.exe",
            "LPT1",
            "lpt9",
            "CON .txt",
        ] {
            assert!(!is_plain_name(name), "{name:?}");
        }
    }
}
