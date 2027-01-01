//! What a swap does to a disk, one step at a time, so that the tests can stop it at each and let each
//! fail.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;

use super::Put;

/// How often Windows is asked again when it refuses what another program looks at just then, a
/// scanner mostly, and after how long.
const TRIES: u32 = if cfg!(windows) { 3 } else { 1 };
const PAUSE: Duration = Duration::from_millis(50);

/// What is at a path, without following a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Is {
    File,
    Folder,
    /// A link, or what is neither.
    Other,
}

pub(super) trait Disk {
    /// What is at `path`, or `None` when nothing is. The folders above it may only be away: see
    /// [`is_missing`].
    fn what(&self, path: &Path) -> io::Result<Option<Is>>;
    /// The names in `folder`, in no order.
    fn names(&self, folder: &Path) -> io::Result<Vec<OsString>>;
    /// A whole file, or `NotFound`.
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
    /// Writes a file whole or not at all, over one that may be there.
    fn put(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;
    /// Makes `folder` and those above it that are not there.
    fn make(&self, folder: &Path) -> io::Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// Removes a file, a link or an empty folder, if it is there.
    fn remove(&self, path: &Path) -> io::Result<()>;
    /// Has what changed in `folder` outlast a power loss. Where the disk cannot, the swap is as good as
    /// without.
    fn sync(&self, folder: &Path);
}

/// The disk there is, with the app's own way to write a file.
pub(super) struct Real<'a> {
    pub(super) put: Put<'a>,
}

impl Disk for Real<'_> {
    fn what(&self, path: &Path) -> io::Result<Option<Is>> {
        match patiently(|| fs::symlink_metadata(path)) {
            Ok(meta) if meta.is_dir() => Ok(Some(Is::Folder)),
            Ok(meta) if meta.is_file() => Ok(Some(Is::File)),
            Ok(_) => Ok(Some(Is::Other)),
            Err(error) if is_missing(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn names(&self, folder: &Path) -> io::Result<Vec<OsString>> {
        fs::read_dir(folder)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect()
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut file = patiently(|| rf_platform::open_regular_file(path))?;
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    fn put(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        (self.put)(path, bytes)
    }

    fn make(&self, folder: &Path) -> io::Result<()> {
        fs::create_dir_all(folder)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        patiently(|| fs::rename(from, to))
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        let removed = match self.what(path)? {
            None => return Ok(()),
            Some(Is::Folder) => patiently(|| fs::remove_dir(path)),
            Some(Is::File) => patiently(|| fs::remove_file(path)),
            // Windows takes away a link to a folder as it does a folder.
            Some(Is::Other) => {
                patiently(|| fs::remove_file(path).or_else(|_| fs::remove_dir(path)))
            }
        };
        match removed {
            Err(error) if is_missing(&error) => Ok(()),
            removed => removed,
        }
    }

    fn sync(&self, folder: &Path) {
        // What is not on the disk yet when the power goes is the older state, never half a file.
        let _ = rf_platform::sync_dir(folder);
    }
}

/// Whether `error` says that there is nothing at the path, for one that is known not to be in the way
/// of a file. A drive of Windows whose server is away can say so too, so that this alone is no reason to
/// take a file of the user's for none.
pub(super) fn is_missing(error: &io::Error) -> bool {
    says_missing(cfg!(windows), error)
}

/// As [`is_missing`], for Windows or another system.
pub(super) fn says_missing(on_windows: bool, error: &io::Error) -> bool {
    match error.raw_os_error() {
        // ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_DIRECTORY. The kind is `NotFound` also where
        // a server or its share does not answer (ERROR_BAD_NETPATH, ERROR_BAD_NET_NAME) and where a drive
        // is none just then (ERROR_INVALID_DRIVE): the file is there, and only out of reach.
        Some(code) if on_windows => matches!(code, 2 | 3 | 267),
        _ => matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        ),
    }
}

/// Does `once` until it works, [`TRIES`] times at most.
fn patiently<T>(once: impl Fn() -> io::Result<T>) -> io::Result<T> {
    let mut tries = TRIES;
    loop {
        tries -= 1;
        match once() {
            Err(error) if tries > 0 && !is_missing(&error) => std::thread::sleep(PAUSE),
            done => return done,
        }
    }
}
