//! Takes an external disk, a disk image or a share out of the system, as Finder's eject does
//! (macOS, MACX-04): what waits to be written is written, and then the disk can be unplugged.
//! Nothing is forced: a disk that a program uses stays, and the error says which program that is
//! where the system knows. [`MountedRoot::ejects`](crate::MountedRoot::ejects) tells which volumes
//! this is for.

use std::fmt;
use std::io;

use rf_core::VPath;

/// Why a disk was not ejected.
#[derive(Debug)]
pub enum EjectError {
    /// A program uses it: its name, where the system tells.
    InUse { by: Option<String> },
    /// Anything else.
    Other(io::Error),
}

impl fmt::Display for EjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EjectError::InUse { by: Some(name) } => write!(f, "{name} uses the disk"),
            EjectError::InUse { by: None } => f.write_str("a program uses the disk"),
            EjectError::Other(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for EjectError {}

/// Ejects the disk whose volume is mounted at `root`, with every volume on it. Waits until what
/// was to be written is written: not for the UI thread. Files that are closed just now, by this
/// process or another, do not keep it.
///
/// # Errors
/// When a program uses it, or the system refuses. The volume is still there then.
pub fn eject(root: &VPath) -> Result<(), EjectError> {
    let Some(local) = root.as_local() else {
        return Err(EjectError::Other(io::ErrorKind::Unsupported.into()));
    };
    imp::eject(local)
}

#[cfg(target_os = "macos")]
pub(crate) use imp::ejects;

#[cfg(target_os = "macos")]
mod imp {
    #![allow(unsafe_code, reason = "NSFileManager and proc_name")]

    use std::io;
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use block2::RcBlock;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2_app_kit::NSRunningApplication;
    use objc2_foundation::{
        NSError, NSFileManager, NSFileManagerUnmountDissentingProcessIdentifierErrorKey,
        NSFileManagerUnmountOptions, NSNumber, NSString, NSURL, NSURLResourceKey,
        NSURLVolumeIsEjectableKey, NSURLVolumeIsInternalKey, NSURLVolumeIsLocalKey,
        NSURLVolumeIsRemovableKey,
    };

    use super::EjectError;

    /// How long the system may take to write what waits, and to answer.
    const DEADLINE: Duration = Duration::from_secs(120);
    /// How long this process may take to close what it reads on the disk.
    const OURS: Duration = Duration::from_secs(3);
    /// The same for another one: the system's own look at new files for a moment, also those that
    /// this process had it look at (thumbnails).
    const OTHERS: Duration = Duration::from_secs(1);
    const PAUSE: Duration = Duration::from_millis(100);
    /// `NSFileManagerUnmountBusyError` of `FoundationErrors.h`.
    const BUSY: isize = 769;

    /// What the system says of one attempt.
    struct Refusal {
        busy: bool,
        /// The process that uses the volume.
        by: Option<i32>,
        text: String,
    }

    pub(super) fn eject(local: &Path) -> Result<(), EjectError> {
        let since = Instant::now();
        loop {
            let Some(refusal) = attempt(local)? else {
                return Ok(());
            };
            let ours = refusal.by.and_then(|id| u32::try_from(id).ok()) == Some(std::process::id());
            let in_use = refusal.busy || refusal.by.is_some();
            if in_use && since.elapsed() < if ours { OURS } else { OTHERS } {
                std::thread::sleep(PAUSE);
                continue;
            }
            return Err(if in_use {
                EjectError::InUse {
                    by: refusal.by.and_then(name_of),
                }
            } else {
                EjectError::Other(io::Error::other(refusal.text))
            });
        }
    }

    /// Asks once: `None` when the disk went.
    fn attempt(local: &Path) -> Result<Option<Refusal>, EjectError> {
        let (tell, answer) = mpsc::channel();
        autoreleasepool(|_| {
            let url = file_url(local)
                .ok_or_else(|| EjectError::Other(io::ErrorKind::InvalidInput.into()))?;
            let done = RcBlock::new(move |error: *mut NSError| {
                // SAFETY: the system gives a valid error, or null when it did it.
                let refusal = unsafe { error.as_ref() }.map(refusal_of);
                let _ = tell.send(refusal);
            });
            let options = NSFileManagerUnmountOptions::AllPartitionsAndEjectDisk
                | NSFileManagerUnmountOptions::WithoutUI;
            // SAFETY: the block owns a `Sender`, which may go to the thread that calls it.
            unsafe {
                NSFileManager::defaultManager()
                    .unmountVolumeAtURL_options_completionHandler(&url, options, &done);
            }
            Ok(())
        })?;
        answer
            .recv_timeout(DEADLINE)
            .map_err(|_| EjectError::Other(io::ErrorKind::TimedOut.into()))
    }

    fn refusal_of(error: &NSError) -> Refusal {
        // SAFETY: a constant of Foundation's.
        let key = unsafe { NSFileManagerUnmountDissentingProcessIdentifierErrorKey };
        let by = error.userInfo().objectForKey(key);
        Refusal {
            busy: error.code() == BUSY,
            by: by.and_then(|id| Some(id.downcast_ref::<NSNumber>()?.intValue())),
            text: error.localizedDescription().to_string(),
        }
    }

    /// The name of process `id`: what the user knows the app by, or the program's own.
    fn name_of(id: i32) -> Option<String> {
        let app = NSRunningApplication::runningApplicationWithProcessIdentifier(id);
        if let Some(name) = app.and_then(|app| app.localizedName()) {
            return Some(name.to_string());
        }
        let mut name = [0_u8; 256];
        // SAFETY: the buffer is as long as the call is told.
        let length = unsafe { libc::proc_name(id, name.as_mut_ptr().cast(), 256) };
        let name = name.get(..usize::try_from(length).ok()?)?;
        (!name.is_empty()).then(|| String::from_utf8_lossy(name).into_owned())
    }

    /// Whether the volume at `local` is on something the user takes away: an external disk, a card,
    /// a disk image, a share of another computer.
    pub(crate) fn ejects(local: &Path) -> bool {
        autoreleasepool(|_| {
            let Some(url) = file_url(local) else {
                return false;
            };
            // SAFETY: constants of Foundation's.
            let (ejectable, removable, internal, on_this_mac) = unsafe {
                (
                    NSURLVolumeIsEjectableKey,
                    NSURLVolumeIsRemovableKey,
                    NSURLVolumeIsInternalKey,
                    NSURLVolumeIsLocalKey,
                )
            };
            flag(&url, ejectable) == Some(true)
                || flag(&url, removable) == Some(true)
                || flag(&url, internal) == Some(false)
                || flag(&url, on_this_mac) == Some(false)
        })
    }

    /// What the volume of `url` says of `key`; `None` when it says nothing.
    fn flag(url: &NSURL, key: &NSURLResourceKey) -> Option<bool> {
        let mut value = None;
        // SAFETY: the keys asked for here all have numbers for their values, which is looked at.
        unsafe { url.getResourceValue_forKey_error(&mut value, key) }.ok()?;
        Some(value?.downcast_ref::<NSNumber>()?.boolValue())
    }

    fn file_url(local: &Path) -> Option<Retained<NSURL>> {
        let text = NSString::from_str(local.to_str()?);
        Some(NSURL::fileURLWithPath_isDirectory(&text, true))
    }

    #[cfg(test)]
    mod tests {
        use std::process::Command;

        use rf_core::VPath;

        use super::super::*;
        use crate::mounted_roots;

        /// A disk image of this test's own, which is detached whatever happens.
        struct Image {
            _folder: tempfile::TempDir,
            root: std::path::PathBuf,
        }

        impl Image {
            /// Mounts a new image under `/Volumes`; `None` where the machine has no images.
            fn mounted() -> Option<Image> {
                let folder = tempfile::tempdir().unwrap();
                let file = folder.path().join("eject.dmg");
                let name = format!("eject-{}", std::process::id());
                let made = Command::new("hdiutil")
                    .args(["create", "-size", "4m", "-fs", "HFS+", "-volname", &name])
                    .arg(&file)
                    .output()
                    .unwrap();
                let attached = Command::new("hdiutil")
                    .args(["attach", "-nobrowse"])
                    .arg(&file)
                    .output()
                    .unwrap();
                if !(made.status.success() && attached.status.success()) {
                    let said = String::from_utf8_lossy(&attached.stderr).into_owned();
                    println!("no disk image here: {said}");
                    return None;
                }
                Some(Image {
                    _folder: folder,
                    root: std::path::Path::new("/Volumes").join(name),
                })
            }
        }

        impl Drop for Image {
            fn drop(&mut self) {
                if self.root.exists() {
                    let _ = Command::new("hdiutil")
                        .args(["detach", "-force"])
                        .arg(&self.root)
                        .output();
                }
            }
        }

        #[test]
        fn a_disk_image_ejects_once_nothing_uses_it() {
            let Some(image) = Image::mounted() else {
                return;
            };
            let root = VPath::local(&image.root).unwrap();
            let listed = |path: &VPath| {
                let roots = mounted_roots();
                roots.into_iter().find(|mounted| mounted.path == *path)
            };
            assert!(listed(&root).unwrap().ejects);
            let system = VPath::local("/").unwrap();
            assert!(!listed(&system).unwrap().ejects, "the system's own disk");

            // Another program has a file open there.
            let file = image.root.join("a.txt");
            std::fs::write(&file, b"a").unwrap();
            let mut other = Command::new("tail").arg("-f").arg(&file).spawn().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(500));
            let refused = eject(&root);
            println!("while tail reads: {refused:?}");
            let _ = other.kill();
            let _ = other.wait();
            assert!(matches!(refused, Err(EjectError::InUse { .. })));
            assert!(file.exists(), "it is still there");

            // This one closes a file while the disk is to go.
            let open = std::fs::File::open(&file).unwrap();
            let closes = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(700));
                drop(open);
            });
            eject(&root).unwrap();
            closes.join().unwrap();
            assert!(!file.exists());
            assert!(listed(&root).is_none());
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::io;
    use std::path::Path;

    use super::EjectError;

    pub(super) fn eject(_local: &Path) -> Result<(), EjectError> {
        Err(EjectError::Other(io::ErrorKind::Unsupported.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_that_is_no_disk_does_not_eject() {
        let place = VPath::parse("shell://computer").unwrap();
        assert!(matches!(eject(&place), Err(EjectError::Other(_))));
        #[cfg(not(target_os = "macos"))]
        {
            let system = VPath::local(std::env::temp_dir()).unwrap();
            assert!(matches!(eject(&system), Err(EjectError::Other(_))));
        }
    }
}
