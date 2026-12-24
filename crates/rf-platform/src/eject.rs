//! Takes an external disk, a disk image or a share out of the system, as Finder's eject does
//! (macOS, MACX-04): what waits to be written is written, and then the disk can be unplugged.
//! Nothing is forced: a disk that a program uses stays, and the error says which program that is
//! where the system knows. [`MountedRoot::ejects`](crate::MountedRoot::ejects) tells which volumes
//! this is for.

use std::fmt;
use std::io;
use std::path::Path;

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

/// Ejects the disk whose volumes are mounted at `roots`, all of them
/// ([`MountedRoot::ejects`](crate::MountedRoot::ejects) tells which are on one). Waits until what was
/// to be written is written: not for the UI thread. Files that are closed just now, by this process
/// or another, do not keep it.
///
/// # Errors
/// When a program uses it, or the system refuses. Some of the volumes may have gone even then:
/// [`is_mounted`] tells.
pub fn eject(roots: &[VPath]) -> Result<(), EjectError> {
    let locals: Option<Vec<&Path>> = roots.iter().map(VPath::as_local).collect();
    match locals {
        Some(locals) if !locals.is_empty() => imp::eject(locals),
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

    pub(super) use super::is_on_its_own as is_mounted;

    use super::EjectError;
    use crate::disk::{DiskId, disk_of};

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

    pub(super) fn eject(mut roots: Vec<&Path>) -> Result<(), EjectError> {
        // Since when something keeps the disk, and what does.
        let mut kept: Option<(Instant, EjectError)> = None;
        // The system takes the whole disk by any of its volumes. One that is in use may have stayed
        // alone, and what was asked for first is not there to ask for again.
        while let Some(&root) = roots.iter().find(|root| is_mounted(root)) {
            let refusal = match attempt(root) {
                Ok(None) => {
                    roots.retain(|other| *other != root);
                    continue;
                }
                Ok(Some(refusal)) => refusal,
                Err(error) => return Err(kept.map_or(error, |(_, before)| before)),
            };
            if !(refusal.busy || refusal.by.is_some()) {
                let error = EjectError::Other(io::Error::other(refusal.text));
                return Err(kept.map_or(error, |(_, before)| before));
            }
            let ours = refusal.by.and_then(|id| u32::try_from(id).ok()) == Some(std::process::id());
            let since = kept.map_or_else(Instant::now, |(since, _)| since);
            let error = EjectError::InUse {
                by: refusal.by.and_then(name_of),
            };
            if since.elapsed() >= if ours { OURS } else { OTHERS } {
                return Err(error);
            }
            kept = Some((since, error));
            std::thread::sleep(PAUSE);
        }
        Ok(())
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

    /// The disk of the volume at `local`, when that is on something the user takes away: an external
    /// disk, a card, a disk image, a share of another computer.
    pub(crate) fn ejects(local: &Path) -> Option<DiskId> {
        autoreleasepool(|_| {
            let url = file_url(local)?;
            // SAFETY: constants of Foundation's.
            let (ejectable, removable, internal, on_this_mac) = unsafe {
                (
                    NSURLVolumeIsEjectableKey,
                    NSURLVolumeIsRemovableKey,
                    NSURLVolumeIsInternalKey,
                    NSURLVolumeIsLocalKey,
                )
            };
            let is_share = flag(&url, on_this_mac) == Some(false);
            let taken_away = is_share
                || flag(&url, ejectable) == Some(true)
                || flag(&url, removable) == Some(true)
                || flag(&url, internal) == Some(false);
            // Of a server's shares each goes alone.
            let alone = || DiskId::new(local.to_string_lossy());
            taken_away.then(|| {
                let disk = if is_share { None } else { disk_of(local).ok() };
                disk.unwrap_or_else(alone)
            })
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
        use std::fmt::Arguments;
        use std::io::Write;
        use std::process::Command;

        use rf_core::VPath;

        use super::super::*;
        use crate::mounted_roots;

        /// Puts what this machine did in the log, that of a test that passes too.
        fn log(line: Arguments<'_>) {
            let _ = writeln!(io::stderr(), "{line}");
        }

        /// Runs `program` and gives what it said; `None`, and the reason in the log, when it failed.
        fn ran(program: &str, args: &[&str]) -> Option<String> {
            let output = Command::new(program).args(args).output().unwrap();
            if !output.status.success() {
                let said = String::from_utf8_lossy(&output.stderr).into_owned();
                log(format_args!("{program} {args:?}: {said}"));
                return None;
            }
            Some(String::from_utf8_lossy(&output.stdout).into_owned())
        }

        /// A disk image of this test's own, which is detached whatever happens.
        struct Image {
            _folder: tempfile::TempDir,
            /// Its device file.
            device: String,
            roots: Vec<VPath>,
        }

        impl Image {
            /// Mounts a new image of `size` whose partitions have the file systems `systems`, under
            /// `/Volumes`; `None` where the machine has no images.
            fn mounted(name: &str, size: &str, systems: &[&str]) -> Option<Image> {
                let folder = tempfile::tempdir().unwrap();
                let file = folder.path().join("eject.dmg");
                let file = file.to_str().unwrap();
                let name = format!("{name}-{}", std::process::id());
                ran(
                    "hdiutil",
                    &["create", "-size", size, "-layout", "NONE", file],
                )?;
                let attached = ran("hdiutil", &["attach", "-nomount", file])?;
                let device = attached.split_whitespace().next()?.to_owned();
                let mut image = Image {
                    _folder: folder,
                    device,
                    roots: Vec::new(),
                };
                let share = format!("{}%", 100 / systems.len());
                let names: Vec<String> = (0..systems.len())
                    .map(|part| format!("{name}-{part}"))
                    .collect();
                let mut args = vec!["partitionDisk", &image.device, "GPT"];
                for (system, name) in systems.iter().zip(&names) {
                    args.extend([*system, name, &share]);
                }
                ran("diskutil", &args)?;
                let volumes = Path::new("/Volumes");
                let roots = names.iter().map(|name| VPath::local(volumes.join(name)));
                image.roots = roots.collect::<Result<_, _>>().unwrap();
                Some(image)
            }
        }

        impl Drop for Image {
            fn drop(&mut self) {
                if self.roots.is_empty() || self.roots.iter().any(is_mounted) {
                    let _ = ran("hdiutil", &["detach", "-force", &self.device]);
                }
            }
        }

        fn listed(path: &VPath) -> Option<crate::MountedRoot> {
            let roots = mounted_roots();
            roots.into_iter().find(|mounted| mounted.path == *path)
        }

        #[test]
        fn a_disk_image_ejects_once_nothing_uses_it() {
            let Some(image) = Image::mounted("eject", "20m", &["HFS+"]) else {
                return;
            };
            let [root] = image.roots.as_slice() else {
                panic!("one volume");
            };
            let disk = listed(root).unwrap().ejects;
            log(format_args!("the disk of the image: {disk:?}"));
            assert!(disk.is_some_and(|disk| format!("{disk:?}").contains("device ")));
            let system = VPath::local("/").unwrap();
            let own = listed(&system).unwrap().ejects;
            assert_eq!(own, None, "the system's own disk");

            // Another program has a file open there.
            let file = root.as_local().unwrap().join("a.txt");
            std::fs::write(&file, b"a").unwrap();
            let mut other = Command::new("tail").arg("-f").arg(&file).spawn().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(500));
            let refused = eject(&image.roots);
            log(format_args!("while tail reads: {refused:?}"));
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
            eject(&image.roots).unwrap();
            closes.join().unwrap();
            assert!(!file.exists() && !is_mounted(root));
            assert_eq!(listed(root), None);
        }

        #[test]
        fn all_the_volumes_of_a_disk_go_together() {
            let Some(image) = Image::mounted("parts", "200m", &["HFS+", "ExFAT", "APFS"]) else {
                return;
            };
            let disks: Vec<_> = image.roots.iter().map(listed).collect();
            log(format_args!("the volumes of one disk: {disks:?}"));
            let disk = disks[0].as_ref().unwrap().ejects.clone();
            assert!(disk.is_some());
            for other in &disks {
                assert_eq!(other.as_ref().unwrap().ejects, disk);
            }

            // One that is in use keeps the disk, whichever of its volumes was asked for first.
            let open = std::fs::File::create(image.roots[1].as_local().unwrap().join("a")).unwrap();
            let refused = eject(&image.roots);
            let left: Vec<bool> = image.roots.iter().map(is_mounted).collect();
            log(format_args!(
                "while a file of the second is open: {refused:?}, {left:?}"
            ));
            assert!(matches!(refused, Err(EjectError::InUse { .. })));
            assert!(left[1]);
            drop(open);
            eject(&image.roots).unwrap();
            assert!(!image.roots.iter().any(is_mounted));
            // What has gone is gone: nothing is left to do.
            eject(&image.roots).unwrap();
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::io;
    use std::path::Path;

    use super::EjectError;

    pub(super) fn eject(_roots: Vec<&Path>) -> Result<(), EjectError> {
        Err(EjectError::Other(io::ErrorKind::Unsupported.into()))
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
        #[cfg(not(target_os = "macos"))]
        {
            let system = VPath::local(std::env::temp_dir()).unwrap();
            assert!(matches!(eject(&[system]), Err(EjectError::Other(_))));
        }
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
