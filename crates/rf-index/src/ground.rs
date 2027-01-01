//! What the keeper of the names asks of the world: the folders ([`Ground`]), who tells of changes in them
//! ([`Sentry`]) and what time it is ([`Clock`]). The tests give it others than the true ones, [`Disk`] and
//! [`SystemClock`].

use std::io;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use rf_core::{Error, VPath};
use rf_platform::{Tell, TreeMark, watch_tree};
use rf_vfs::{CancelToken, LocalProvider, Provider};

use crate::places::Place;
use crate::store::{Item, ItemKind};

/// The folders. Any of these may wait for a disk that does not answer.
///
/// No error says which file it is about: nobody is to find names in what is written of it.
pub trait Ground: Send + Sync {
    /// What is in `folder`. A folder that another volume is mounted on comes as a link: what is there is
    /// not of this place.
    fn list(&self, folder: &Path, cancel: &CancelToken) -> io::Result<Vec<Item>>;

    /// What is at `path` now. `None` if there is nothing.
    fn look(&self, path: &Path) -> io::Result<Option<Item>>;

    /// Whether `folder` may be read at all. If not, the system would ask the user about it.
    fn may_read(&self, folder: &Path) -> bool;
}

/// Tells of changes.
pub trait Sentry: Send + Sync {
    /// Tells of what changes below `place`, as [`rf_platform::watch_tree`] does. What it gives ends that
    /// when it is dropped, which waits for nothing.
    fn watch(
        &self,
        place: &Place,
        since: Option<TreeMark>,
        tell: Tell,
    ) -> io::Result<Box<dyn Send>>;
}

pub trait Clock: Send + Sync {
    fn now(&self) -> SystemTime;

    /// The time since some moment: nobody sets this clock.
    fn since_start(&self) -> Duration;
}

/// The clocks of the system.
#[derive(Debug)]
pub struct SystemClock(Instant);

impl Default for SystemClock {
    fn default() -> SystemClock {
        SystemClock(Instant::now())
    }
}

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn since_start(&self) -> Duration {
        self.0.elapsed()
    }
}

/// The disks of this computer.
#[derive(Clone, Copy, Debug, Default)]
pub struct Disk;

impl Ground for Disk {
    fn list(&self, folder: &Path, cancel: &CancelToken) -> io::Result<Vec<Item>> {
        let path = local(folder)?;
        let here = volume_of(folder);
        let mut items = Vec::new();
        LocalProvider
            .list(&path, cancel, &mut |entries| {
                items.extend(entries.iter().map(|entry| seen_from(here, entry)));
            })
            .map_err(nameless)?;
        Ok(items)
    }

    fn look(&self, path: &Path) -> io::Result<Option<Item>> {
        let entry = match LocalProvider.stat(&local(path)?).map_err(nameless) {
            Ok(entry) => entry,
            // A folder on the way is a file by now: then there is nothing here either.
            Err(error) if is_absent(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        let here = path.parent().and_then(volume_of);
        Ok(Some(seen_from(here, &entry)))
    }

    fn may_read(&self, folder: &Path) -> bool {
        rf_platform::may_be_searched(folder, false) || has_full_access()
    }
}

impl Sentry for Disk {
    fn watch(
        &self,
        place: &Place,
        since: Option<TreeMark>,
        tell: Tell,
    ) -> io::Result<Box<dyn Send>> {
        let watch = watch_tree(&place.root, place.leave_out.folders.clone(), since, tell)?;
        Ok(Box::new(watch))
    }
}

/// Whether an error says that there is nothing at the path that was asked for.
pub(crate) fn is_absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

fn local(path: &Path) -> io::Result<VPath> {
    VPath::local(path).map_err(|_| io::ErrorKind::InvalidInput.into())
}

/// The error without the path that it is about.
fn nameless(error: Error) -> io::Error {
    match error {
        Error::Io { source, .. } => source,
        Error::Cancelled => io::ErrorKind::Interrupted.into(),
        Error::Unsupported(_) => io::ErrorKind::Unsupported.into(),
        _ => io::ErrorKind::Other.into(),
    }
}

/// The item that `entry` is for who looks at it from a folder on the volume `here`.
fn seen_from(here: Option<u64>, entry: &rf_core::Entry) -> Item {
    let mut item = Item::from(entry);
    let there = entry.volume_id.map(|volume| volume.0);
    // On Windows the folder that a volume is mounted on is a link already.
    let is_of_another = cfg!(unix) && here.is_some() && there.is_some() && here != there;
    if item.kind == ItemKind::Folder && is_of_another {
        item.kind = ItemKind::Link;
    }
    item
}

/// The number of the volume that `folder` is on. `None` where a folder of another one is known otherwise.
#[cfg(unix)]
fn volume_of(folder: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;

    std::fs::metadata(folder).ok().map(|meta| meta.dev())
}

#[cfg(not(unix))]
fn volume_of(_folder: &Path) -> Option<u64> {
    None
}

/// Whether the app has Full Disk Access (macOS). To find that out reads a folder, so it is asked for once
/// in a while, and only when it decides something.
fn has_full_access() -> bool {
    const GOOD_FOR: Duration = Duration::from_secs(30);
    static KNOWN: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    match *known {
        Some((at, has)) if at.elapsed() < GOOD_FOR => has,
        _ => {
            let has = rf_platform::has_full_disk_access();
            *known = Some((Instant::now(), has));
            has
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn names(items: &[Item]) -> Vec<(String, ItemKind)> {
        let mut names: Vec<_> = items
            .iter()
            .map(|item| (item.name.to_string_lossy().into_owned(), item.kind))
            .collect();
        names.sort_by(|one, other| one.0.cmp(&other.0));
        names
    }

    #[test]
    fn a_folder_is_listed_and_what_is_gone_is_told_as_nothing() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("a.txt"), "four").unwrap();

        let listed = Disk.list(dir.path(), &CancelToken::new()).unwrap();
        let expected = [
            ("a.txt".to_owned(), ItemKind::File),
            ("sub".to_owned(), ItemKind::Folder),
        ];
        assert_eq!(names(&listed), expected);

        let file = Disk.look(&dir.path().join("a.txt")).unwrap().unwrap();
        assert_eq!((file.name.to_str(), file.size), (Some("a.txt"), 4));
        let folder = Disk.look(&dir.path().join("sub")).unwrap().unwrap();
        assert_eq!(folder.kind, ItemKind::Folder);
        assert_eq!(Disk.look(&dir.path().join("b.txt")).unwrap(), None);
        // What is asked for below a file is not there either.
        assert_eq!(
            Disk.look(&dir.path().join("a.txt").join("b")).unwrap(),
            None
        );
    }

    #[test]
    fn an_error_says_no_name() {
        let dir = tempfile::tempdir().unwrap();
        let error = Disk
            .list(&dir.path().join("secret"), &CancelToken::new())
            .unwrap_err();
        assert!(is_absent(&error));
        assert!(!error.to_string().contains("secret"));
        assert!(!format!("{error:?}").contains("secret"));

        let cancel = CancelToken::new();
        cancel.cancel();
        let error = Disk.list(dir.path(), &cancel).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    }

    /// `/proc` is on a volume of its own, in the folder `/`.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_with_another_volume_on_it_comes_as_a_link() {
        let listed = Disk.list(Path::new("/"), &CancelToken::new()).unwrap();
        let proc = listed.iter().find(|item| item.name == "proc").unwrap();
        assert_eq!(proc.kind, ItemKind::Link);
        let proc = Disk.look(Path::new("/proc")).unwrap().unwrap();
        assert_eq!(proc.kind, ItemKind::Link);
    }
}
