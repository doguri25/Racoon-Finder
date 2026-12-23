//! Whether a drive has been there all the while.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use crate::fsops;

/// A folder that is kept open, to tell later whether its drive has been there ever since.
///
/// What was written to a file may not be on its drive yet once the file is closed (see
/// [`outlives_close`](crate::outlives_close)). When the drive is pulled out then, it is lost, and nobody is
/// told: put back, the drive has a file at that path, and has all of what the system gives it then. But
/// what was open on it before is of no more use.
///
/// It keeps the volume from being unmounted, as any open file does.
#[derive(Debug)]
pub struct Presence {
    folder: File,
    path: PathBuf,
    volume: u64,
}

impl Presence {
    /// Opens `folder`, the native path (on Windows the extended-length form). `None` where what is written
    /// does not outlive the close of a file: there it is synced before that, and nothing waits.
    pub fn of(folder: &Path) -> io::Result<Option<Presence>> {
        let opened = fsops::open_dir_to_flush(folder)?;
        Ok(fsops::own_volume(&opened).map(|volume| Presence {
            folder: opened,
            path: folder.to_owned(),
            volume,
        }))
    }

    /// The same number for all folders of a volume.
    pub fn volume(&self) -> u64 {
        self.volume
    }

    /// Fails when the volume has not been there all the while, or when nobody can say.
    ///
    /// - Unix: another volume is at the path now, or none; or the folder that is open is of no volume.
    /// - Windows: the open folder is flushed, which fails for good once its volume was gone.
    pub fn confirm(&self) -> io::Result<()> {
        fsops::is_still_there(&self.folder, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_stays_is_there_all_the_while() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        let inner = path.join("a");
        std::fs::create_dir(&inner).unwrap();
        let [first, second] =
            [&path, &inner].map(|folder| Presence::of(folder).unwrap().expect("a local disk"));
        assert_eq!(first.volume(), second.volume());
        std::fs::write(inner.join("b"), "b").unwrap();
        first.confirm().unwrap();
        second.confirm().unwrap();
        assert!(Presence::of(&path.join("no")).is_err());
        assert!(Presence::of(&inner.join("b")).is_err());
    }

    /// Another folder in its place is what another drive at its path is.
    #[cfg(unix)]
    #[test]
    fn another_one_at_its_path_is_not_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        std::fs::create_dir(&path).unwrap();
        let presence = Presence::of(&path).unwrap().expect("a local disk");
        std::fs::rename(&path, dir.path().join("b")).unwrap();
        assert!(presence.confirm().is_err());
        std::fs::create_dir(&path).unwrap();
        assert!(presence.confirm().is_err());
    }
}
