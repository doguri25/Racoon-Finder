//! Takes an external disk, a memory card, a disc, a disk image or (macOS) a share out of the system,
//! as the file managers of the systems do (MACX-04): what waits to be written is written, and then the
//! disk can be unplugged. Nothing is forced: a disk that a program uses stays, and the error says which
//! program that is where the system knows. [`MountedRoot::ejects`](crate::MountedRoot::ejects) tells
//! which volumes this is for.
//!
//! - **macOS:** `NSFileManager` takes the whole disk out by any of its volumes.
//! - **Windows:** the device that the disk is, or is in, is ejected as by 하드웨어 안전하게 제거. A card
//!   in a reader and a disc leave their drive in place: their volumes are locked and dismounted, and the
//!   drive lets go of them.
//! - **Linux:** `UDisks2` unmounts the volumes and ejects the drive, or turns it off.

use std::fmt;
use std::io;
use std::path::Path;
#[cfg(any(windows, target_os = "linux", test))]
use std::time::{Duration, Instant};

use rf_core::VPath;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
pub(crate) mod signals;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use self::linux as imp;
#[cfg(target_os = "macos")]
use self::macos as imp;
#[cfg(windows)]
use self::windows as imp;

/// The disk of the volume at `local`, when that is on something the user takes away.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(crate) use self::imp::ejects;
#[cfg(windows)]
pub(crate) use self::windows::what_it_says;

/// What the user can do with a disk that has gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ejected {
    /// Take it away: it can be unplugged, or is out of its drive.
    Free,
    /// Nothing, for it was no thing: a disk image, or a share of another computer.
    Unmounted,
}

/// Why a disk was not ejected.
#[derive(Debug)]
pub enum EjectError {
    /// A program uses it: its name, where the system tells.
    InUse { by: Option<String> },
    /// The system said that it went, and it is still there: a drive that does not let go of what is in it.
    Stays,
    /// The system has not said that it is done, and may still be writing to it: it is not to be
    /// unplugged, though its folder may be gone.
    Unfinished,
    /// Anything else.
    Other(io::Error),
}

impl fmt::Display for EjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EjectError::InUse { by: Some(name) } => write!(f, "{name} uses the disk"),
            EjectError::InUse { by: None } => f.write_str("a program uses the disk"),
            EjectError::Stays => f.write_str("the drive did not let go of the disk"),
            EjectError::Unfinished => f.write_str("the disk may still be written to"),
            EjectError::Other(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for EjectError {}

/// The top folders of all the volumes that go when the disk of those at `roots` is ejected, `roots`
/// first. The system is asked anew: another disk may have come in the place of the one that
/// [`mounted_roots`](crate::mounted_roots) found, and a volume may be mounted where that does not look.
/// Not for the UI thread.
pub fn all_of(roots: &[VPath]) -> Vec<VPath> {
    let locals: Vec<&Path> = roots.iter().filter_map(VPath::as_local).collect();
    let mut all = roots.to_vec();
    for place in imp::all_of(&locals) {
        all.extend(
            VPath::local(place)
                .ok()
                .filter(|place| !all.contains(place)),
        );
    }
    all
}

/// Ejects the disk whose volumes are mounted at `roots`, all of them
/// ([`MountedRoot::ejects`](crate::MountedRoot::ejects) tells which are on one, and [`all_of`] what is
/// there now). Waits until what was to be written is written, and on Linux while the system asks the
/// user for a password: not for the UI thread. Files that are closed just now, by this process or
/// another, do not keep it, and the watches of this process ([`watch_dir`](crate::watch_dir)) let go of
/// it by themselves.
///
/// # Errors
/// When a program uses it, or the system refuses. Some of the volumes may have gone even then:
/// [`is_mounted`] tells.
pub fn eject(roots: &[VPath]) -> Result<Ejected, EjectError> {
    let locals: Option<Vec<&Path>> = roots.iter().map(VPath::as_local).collect();
    match locals {
        Some(locals) if !locals.is_empty() => imp::eject(&locals),
        _ => Err(EjectError::Other(io::ErrorKind::Unsupported.into())),
    }
}

/// Whether a volume is mounted at `root`: a folder that is there and on another one than the folder
/// it is in. It waits for the volume: not for the UI thread.
pub fn is_mounted(root: &VPath) -> bool {
    root.as_local().is_some_and(imp::is_mounted)
}

/// The device of the folder at `local` and that of the one it is in differ. A volume that does not
/// answer as it should is there.
#[cfg(unix)]
fn is_on_its_own(local: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    let device = |path: &Path| std::fs::symlink_metadata(path).map(|meta| meta.dev());
    match (device(local), local.parent().map(device)) {
        (Ok(own), Some(Ok(above))) => own != above,
        (Err(error), _) => error.kind() != io::ErrorKind::NotFound,
        _ => true,
    }
}

/// How long something may keep the disk that is only about to be closed. This process may close what
/// it reads there just now, and neither Windows nor Linux says that it is the one.
#[cfg(any(windows, target_os = "linux"))]
const PATIENCE: Duration = Duration::from_secs(3);

/// Makes `attempt` again and again while it finds the disk in use, for as long as `patience` after it
/// did so first: an attempt itself may take long, for what waits is written.
#[cfg(any(windows, target_os = "linux"))]
fn patiently<T>(
    patience: Duration,
    mut attempt: impl FnMut() -> Result<T, EjectError>,
) -> Result<T, EjectError> {
    const PAUSE: Duration = Duration::from_millis(200);

    let mut since: Option<Instant> = None;
    loop {
        match attempt() {
            Err(EjectError::InUse { .. })
                if since.get_or_insert_with(Instant::now).elapsed() < patience =>
            {
                std::thread::sleep(PAUSE);
            }
            answer => return answer,
        }
    }
}

/// Waits until what the system said that it took out is not there any more: that may take a moment.
/// What is still there after `limit` has not gone, whatever was said.
#[cfg(any(windows, test))]
fn wait_until_gone(limit: Duration, mut is_there: impl FnMut() -> bool) -> Result<(), EjectError> {
    const PAUSE: Duration = Duration::from_millis(50);

    let since = Instant::now();
    while is_there() && since.elapsed() < limit {
        std::thread::sleep(PAUSE);
    }
    if is_there() {
        return Err(EjectError::Stays);
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod imp {
    use std::io;
    use std::path::{Path, PathBuf};

    use super::{EjectError, Ejected};

    pub(super) fn eject(_roots: &[&Path]) -> Result<Ejected, EjectError> {
        Err(EjectError::Other(io::ErrorKind::Unsupported.into()))
    }

    pub(super) fn all_of(_roots: &[&Path]) -> Vec<PathBuf> {
        Vec::new()
    }

    #[cfg(unix)]
    pub(super) use super::is_on_its_own as is_mounted;

    #[cfg(not(unix))]
    pub(super) fn is_mounted(local: &Path) -> bool {
        local.exists()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_that_is_no_disk_does_not_eject() {
        let place = VPath::parse("shell://computer").unwrap();
        assert!(matches!(eject(&[place]), Err(EjectError::Other(_))));
        assert!(matches!(eject(&[]), Err(EjectError::Other(_))));
        // A folder is no disk, nor is that of the system one that the user takes away.
        #[cfg(not(target_os = "macos"))]
        for place in [
            std::env::temp_dir(),
            if cfg!(windows) { "C:\\" } else { "/" }.into(),
        ] {
            let place = VPath::local(place).unwrap();
            assert!(matches!(eject(&[place]), Err(EjectError::Other(_))));
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn what_uses_the_disk_is_given_time_to_let_go() {
        let in_use = || Err(EjectError::InUse { by: None });
        let mut attempts = 0;
        let long = Duration::from_secs(60);
        let answer: Result<(), _> = patiently(long, || {
            attempts += 1;
            if attempts < 3 { in_use() } else { Ok(()) }
        });
        assert!(answer.is_ok());
        assert_eq!(attempts, 3);
        // One that does not let go keeps it.
        let answer = patiently(Duration::ZERO, in_use);
        assert!(matches!(answer, Err(EjectError::InUse { by: None })));
        // Another error is no reason to ask again.
        let mut attempts = 0;
        let answer: Result<(), _> = patiently(long, || {
            attempts += 1;
            Err(EjectError::Other(io::ErrorKind::PermissionDenied.into()))
        });
        assert!(matches!(answer, Err(EjectError::Other(_))));
        assert_eq!(attempts, 1);
    }

    #[test]
    fn a_disk_that_is_still_there_has_not_gone() {
        let mut looks = 0;
        let goes = || {
            looks += 1;
            looks < 3
        };
        assert!(wait_until_gone(Duration::from_secs(60), goes).is_ok());
        assert!(looks >= 3, "{looks}");
        let answer = wait_until_gone(Duration::from_millis(1), || true);
        assert!(matches!(answer, Err(EjectError::Stays)), "{answer:?}");
    }

    #[test]
    fn what_is_no_disk_goes_alone() {
        let places = [VPath::parse("shell://computer").unwrap()];
        assert_eq!(all_of(&places), places);
        assert_eq!(all_of(&[]), []);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_of_the_disk_is_no_volume() {
        let dir = tempfile::tempdir().unwrap();
        let folder = VPath::local(dir.path()).unwrap();
        assert!(!is_mounted(&folder));
        assert!(!is_mounted(&folder.join("none").unwrap()));
        assert!(is_mounted(&VPath::local("/").unwrap()));
        assert!(is_mounted(&VPath::local("/dev").unwrap()));
    }
}
