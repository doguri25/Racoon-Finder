//! How the app reaches files: the disks and the places of the shell through `rf_vfs`, and the
//! insides of archives through one `rf_archive::ArchiveProvider`, which every window, worker and
//! job shares. A password given in one place opens the archive in all of them, and so does the
//! encoding chosen for its names.

use std::path::PathBuf;
use std::sync::Arc;

use rf_archive::ArchiveProvider;
use rf_vfs::Vfs;

#[derive(Clone, Debug)]
pub struct Files {
    archives: Arc<ArchiveProvider>,
}

impl Files {
    /// Archives keep what they must keep for a while in files of the folder `temp`, which is made
    /// when it is needed.
    pub fn new(temp: PathBuf) -> Files {
        Files {
            archives: Arc::new(ArchiveProvider::new(temp)),
        }
    }

    pub fn archives(&self) -> &Arc<ArchiveProvider> {
        &self.archives
    }

    /// Every place the app lists and its jobs work in.
    pub fn all(&self) -> Vfs {
        self.with_archives(Vfs::with_local_and_shell())
    }

    /// The places whose files the app reads the contents of (빠른 보기, 체크섬): not the shell's,
    /// whose items lie in a folder of the system.
    pub fn readable(&self) -> Vfs {
        self.with_archives(Vfs::with_local())
    }

    fn with_archives(&self, mut vfs: Vfs) -> Vfs {
        let archives: Arc<ArchiveProvider> = Arc::clone(&self.archives);
        vfs.register(archives);
        vfs
    }
}
