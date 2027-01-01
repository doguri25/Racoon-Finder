//! Which disks belong to this machine, for what is to read a whole disk by itself: no stick, no server and
//! no drive that a program plays, as those of the clouds.

use std::path::Path;

use crate::disk::DiskId;
#[cfg(any(test, windows))]
use crate::eject::signals::{Described, Number, is_image, is_taken_away};

/// The disk of this machine that the volume with the top folder `root` is on. `None` for one that is made
/// to be taken out, on a server, or played by a program, and for one that does not say what it is.
///
/// It asks the disk, so it takes as long as that takes to answer.
pub fn fixed_disk_of(root: &Path) -> Option<DiskId> {
    imp::is_fixed(root).then(|| crate::disk::disk_of(root).ok())?
}

#[cfg(windows)]
mod imp {
    use std::path::Path;

    pub(super) fn is_fixed(root: &Path) -> bool {
        let (kind, number, disk) = crate::eject::what_it_says(root);
        super::is_fixed(kind, number, disk.as_ref())
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod imp {
    use std::path::Path;

    pub(super) fn is_fixed(root: &Path) -> bool {
        crate::medium::is_local(root) && crate::eject::ejects(root).is_none()
    }
}

/// What is taken out there is not known.
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod imp {
    use std::path::Path;

    pub(super) fn is_fixed(_root: &Path) -> bool {
        false
    }
}

/// Whether a volume is on a disk of this machine: by the `kind` of its drive (`GetDriveTypeW`), the
/// `number` of the one disk that it is on, and what that says of itself. Programs that play a drive, and
/// say that it is a fixed one, have no number or no words for it.
#[cfg(any(test, windows))]
fn is_fixed(kind: u32, number: Option<Number>, disk: Option<&Described>) -> bool {
    const DRIVE_FIXED: u32 = 3;
    /// A disk, and no disc or tape.
    const FILE_DEVICE_DISK: u32 = 7;

    let is_disk = number.is_some_and(|(kind, _)| kind == FILE_DEVICE_DISK);
    let is_of_this_machine = |disk: &Described| !is_taken_away(kind, Some(disk)) && !is_image(disk);
    kind == DRIVE_FIXED && is_disk && disk.is_some_and(is_of_this_machine)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_disk_that_proves_to_be_of_this_machine_counts() {
        const REMOVABLE: u32 = 2;
        const FIXED: u32 = 3;
        const REMOTE: u32 = 4;
        const CDROM: u32 = 5;
        const RAM: u32 = 6;
        /// `FILE_DEVICE_DISK`, and `FILE_DEVICE_CD_ROM`.
        const DISK: u32 = 7;
        const DISC: u32 = 2;

        let on = |bus: u32, removable: bool| {
            Some(Described {
                removable,
                bus,
                product: String::new(),
            })
        };
        for (what, kind, number, disk, fixed) in [
            ("NVMe", FIXED, Some((DISK, 0)), on(17, false), true),
            ("SATA", FIXED, Some((DISK, 1)), on(11, false), true),
            ("RAID", FIXED, Some((DISK, 0)), on(8, false), true),
            ("storage space", FIXED, Some((DISK, 4)), on(16, false), true),
            ("USB disk", FIXED, Some((DISK, 2)), on(7, false), false),
            ("USB stick", REMOVABLE, Some((DISK, 2)), on(7, true), false),
            ("card", REMOVABLE, Some((DISK, 3)), on(12, true), false),
            ("CD", CDROM, Some((DISC, 0)), on(3, true), false),
            ("server", REMOTE, None, None, false),
            ("VHD", FIXED, Some((DISK, 5)), on(15, false), false),
            ("played disk", FIXED, Some((DISK, 5)), on(14, false), false),
            ("drive of a program", FIXED, None, None, false),
            (
                "one that has words alone",
                FIXED,
                None,
                on(11, false),
                false,
            ),
            ("one of no disk", FIXED, Some((34, 0)), on(11, false), false),
            ("without a word", FIXED, Some((DISK, 0)), None, false),
            ("memory", RAM, Some((DISK, 0)), on(11, false), false),
        ] {
            assert_eq!(is_fixed(kind, number, disk.as_ref()), fixed, "{what}");
        }
    }

    /// Where the tests run is a disk of its own, one of a container, or a network folder.
    #[test]
    fn a_fixed_disk_is_known_by_the_name_of_every_disk() {
        let root = Path::new(if cfg!(windows) { r"C:\" } else { "/" });
        if let Some(disk) = fixed_disk_of(root) {
            assert_eq!(disk, crate::disk_of(root).unwrap());
        }
        assert_eq!(fixed_disk_of(Path::new("/nowhere/at/all")), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_disk_that_macos_is_on_is_one_of_this_machine() {
        assert!(fixed_disk_of(Path::new("/")).is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn what_a_program_or_the_kernel_plays_is_none() {
        assert_eq!(fixed_disk_of(Path::new("/proc")), None);
    }
}
