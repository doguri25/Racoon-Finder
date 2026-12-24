//! How the app reaches files: the disks and the places of the shell through `rf_vfs`, and the
//! insides of archives through one `rf_archive::ArchiveProvider`, which every window, worker and
//! job shares. A password given in one place opens the archive in all of them, and so does the
//! encoding chosen for its names.
//!
//! What is taken out of an archive only for a while lies in one folder of the app: [`WORK`] holds
//! the provider's own files, [`OPEN`] the copies other apps open ([`Files::folder_for_copy`]). The
//! copies go as the app ends ([`Files::delete_copies`]), and what an app that was cut off left
//! there, or one that could not delete a copy still open elsewhere, goes at the next start
//! ([`sweep`]).

use std::fs::{self, DirBuilder};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use rf_archive::ArchiveProvider;
use rf_preview::document::copies_left_in;
use rf_vfs::Vfs;

/// The folder of the archive provider's files, in the one given to [`Files::new`].
const WORK: &str = "work";
/// The folder of the copies made to be opened, there too.
const OPEN: &str = "open";

#[derive(Clone, Debug)]
pub struct Files {
    archives: Arc<ArchiveProvider>,
    copies: Arc<Copies>,
}

/// The files of archives copied out for other apps to open, each in a folder of its own.
#[derive(Debug)]
struct Copies {
    place: PathBuf,
    made: Mutex<Vec<PathBuf>>,
}

impl Files {
    /// What is kept for a while goes into the folder `temp`, which is made when it is needed.
    pub fn new(temp: &Path) -> Files {
        Files {
            archives: Arc::new(ArchiveProvider::new(temp.join(WORK))),
            copies: Arc::new(Copies {
                place: temp.join(OPEN),
                made: Mutex::default(),
            }),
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

    /// Makes a folder that nobody else may look into, for one file of an archive to be opened
    /// from. Blocks; a worker's.
    pub fn folder_for_copy(&self) -> io::Result<PathBuf> {
        let place = &self.copies.place;
        let mut builder = DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(place)?;
        let mut own = tempfile::Builder::new();
        own.prefix("");
        // By itself, wherever it is: the place above may have been there with other rights.
        #[cfg(unix)]
        own.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let folder = own.tempdir_in(place)?.keep();
        let mut made = self.copies.made.lock();
        made.as_mut()
            .unwrap_or_else(|broken| broken.get_mut())
            .push(folder.clone());
        Ok(folder)
    }

    /// Where copies go that documents in the preview make for a program to read, and delete again:
    /// what they leave goes as the other copies do.
    pub fn place_of_copies(&self) -> &Path {
        &self.copies.place
    }

    /// Deletes the copies made to be opened, as far as the apps that have them open let it. Blocks.
    pub fn delete_copies(&self) {
        let mut made = std::mem::take(
            &mut *self
                .copies
                .made
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        made.extend(copies_left_in(&self.copies.place));
        if made.is_empty() {
            return;
        }
        delete(&made);
        // Not while something is left in it.
        let _ = fs::remove_dir(&self.copies.place);
    }
}

/// Deletes what an earlier run of the app left in `temp`, on a worker thread. Called before
/// anything is put there: what lies there now is listed first, so nothing of this run goes.
pub fn sweep(temp: &Path) {
    let left: Vec<PathBuf> = [WORK, OPEN]
        .iter()
        .filter_map(|folder| fs::read_dir(temp.join(folder)).ok())
        .flatten()
        .filter_map(|item| item.ok().map(|item| item.path()))
        .collect();
    if left.is_empty() {
        return;
    }
    // Without a thread it waits for the next start.
    let _ = std::thread::Builder::new()
        .name("rf-ui-sweep".into())
        .spawn(move || delete(&left));
}

/// Deletes `items`, folders with what is in them; what cannot be deleted stays. A link goes, not
/// what it leads to.
fn delete(items: &[PathBuf]) {
    for item in items {
        let is_dir = fs::symlink_metadata(item).is_ok_and(|about| about.is_dir());
        let _ = if is_dir {
            #[cfg(windows)]
            let_go(item);
            fs::remove_dir_all(item)
        } else {
            fs::remove_file(item)
        };
    }
}

/// Lets the copies in `folder` be deleted: Windows deletes no read-only file.
#[cfg(windows)]
#[expect(
    clippy::permissions_set_readonly_false,
    reason = "on Windows it takes the read-only attribute off, no more"
)]
fn let_go(folder: &Path) {
    for item in fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(about) = item.metadata() else { continue };
        let mut access = about.permissions();
        if about.is_file() && access.readonly() {
            access.set_readonly(false);
            let _ = fs::set_permissions(item.path(), access);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// A read-only copy, as one that was opened.
    fn copy_in(folder: &Path) -> PathBuf {
        let copy = folder.join("a.txt");
        fs::write(&copy, "a").expect("written");
        let mut access = fs::metadata(&copy).expect("there").permissions();
        access.set_readonly(true);
        fs::set_permissions(&copy, access).expect("read-only");
        copy
    }

    #[test]
    fn the_copies_are_gone_at_the_end() {
        let dir = tempfile::tempdir().expect("a folder");
        let temp = dir.path().join("inside");
        let files = Files::new(&temp);
        // Nothing is made before it is needed, and nothing goes that is not the app's.
        assert!(!temp.exists());
        fs::create_dir_all(temp.join(OPEN)).expect("a folder");
        fs::write(temp.join(OPEN).join("other"), "b").expect("written");

        let folders = [files.folder_for_copy(), files.clone().folder_for_copy()];
        let folders = folders.map(|folder| folder.expect("a folder"));
        assert_ne!(folders[0], folders[1]);
        let copies = [copy_in(&folders[0]), copy_in(&folders[1])];
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&folders[0])
                .expect("there")
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "only the user looks into it: {mode:o}");
        }
        files.delete_copies();
        assert!(copies.iter().chain(&folders).all(|path| !path.exists()));
        assert!(temp.join(OPEN).join("other").exists());
        // Once is enough.
        files.delete_copies();
        // What a document in the preview left goes too, though the app made nothing itself.
        let own = temp
            .join(OPEN)
            .join(format!("document-{}-0", std::process::id()));
        fs::create_dir(&own).expect("a folder");
        copy_in(&own);
        files.delete_copies();
        assert!(!own.exists() && temp.join(OPEN).join("other").exists());
    }

    #[test]
    fn a_start_deletes_what_an_earlier_run_left() {
        let dir = tempfile::tempdir().expect("a folder");
        let earlier = Files::new(dir.path());
        let left = earlier.folder_for_copy().expect("a folder");
        copy_in(&left);
        fs::create_dir_all(dir.path().join(WORK)).expect("a folder");
        let work = dir.path().join(WORK).join("a.tmp");
        fs::write(&work, "a").expect("written");
        fs::write(dir.path().join("settings.toml"), "a").expect("written");

        sweep(dir.path());
        let files = Files::new(dir.path());
        let kept = copy_in(&files.folder_for_copy().expect("a folder"));
        let end = Instant::now() + Duration::from_secs(20);
        while left.exists() || work.exists() {
            assert!(Instant::now() < end, "it goes in time");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(kept.exists() && dir.path().join("settings.toml").exists());
        files.delete_copies();
    }
}
