//! Copies that move nothing (XFER-05): on some file systems a new file can share the blocks of another
//! one, and gets its own only where one of the two is written to.

use rf_core::{Error, Result, VPath};

use crate::fsops::open_regular_file;

/// Whether there was a way to make a copy of a file without reading it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    /// There was. The copy is there, and is so long.
    Taken(u64),
    /// Not of this file, or not at this path. Another one may be.
    NotThis,
    /// Not on this file system, or not from the one volume to the other.
    NotHere,
}

/// Makes `to` a file with the content of `from`, which it shares the blocks of.
///
/// - macOS: `fclonefileat` (APFS).
/// - Windows: `FSCTL_DUPLICATE_EXTENTS_TO_FILE` (ReFS, which a Dev Drive is).
/// - Linux: `FICLONE` (Btrfs, XFS, bcachefs, and overlays of them).
///
/// Where that cannot be, and also when `from` cannot be read or there is something at `to`, nothing was
/// made, and `from` is to be copied in the usual way, which tells what is wrong. On most volumes that takes
/// no more than to open `from`. After an error, what is at `to` was made by this.
///
/// What else `to` has is not to be relied on: on macOS it has the extended attributes, the times and the
/// permissions of `from`, but its owner can always read and write it, and it is not locked.
pub fn clone_file(from: &VPath, to: &VPath) -> Result<Shortcut> {
    let (Some(source), Some(target)) = (from.to_extended_length(), to.to_extended_length()) else {
        return Ok(Shortcut::NotHere);
    };
    let Ok(source) = open_regular_file(&source) else {
        return Ok(Shortcut::NotThis);
    };
    imp::clone_file(&source, &target).map_err(|e| Error::io("clone_file", to.clone(), e))
}

#[cfg(target_os = "macos")]
mod imp {
    use std::fs::{self, File, Permissions};
    use std::io;
    use std::os::macos::fs::MetadataExt;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use rustix::fs::{CWD, CloneFlags, fclonefileat};
    use rustix::io::Errno;

    use super::Shortcut;

    /// `SF_DATALESS`: what is in the file is in the cloud.
    const DATALESS: u32 = 0x4000_0000;

    pub fn clone_file(source: &File, target: &Path) -> io::Result<Shortcut> {
        // Such a file is fetched when it is read.
        let is_here = source
            .metadata()
            .is_ok_and(|meta| meta.st_flags() & DATALESS == 0);
        if !is_here {
            return Ok(Shortcut::NotThis);
        }
        match fclonefileat(source, CWD, target, CloneFlags::NOOWNERCOPY) {
            Ok(()) => {}
            Err(Errno::NOTSUP | Errno::XDEV) => return Ok(Shortcut::NotHere),
            Err(_) => return Ok(Shortcut::NotThis),
        }
        crate::meta::unlock(target)?;
        let made = fs::symlink_metadata(target)?;
        let mode = made.permissions().mode();
        if mode & 0o600 != 0o600 {
            fs::set_permissions(target, Permissions::from_mode(mode | 0o600))?;
        }
        Ok(Shortcut::Taken(made.len()))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::fs::{self, File};
    use std::io;
    use std::path::Path;

    use rustix::fs::{fstatfs, ioctl_ficlone};
    use rustix::io::Errno;

    use super::Shortcut;

    /// The file systems that may be able to: Btrfs, XFS, bcachefs and overlayfs. The others are not asked,
    /// for that takes a file to be made and removed.
    const ABLE: [u64; 4] = [0x9123_683E, 0x5846_5342, 0xCA45_1A4E, 0x794C_7630];

    pub fn clone_file(source: &File, target: &Path) -> io::Result<Shortcut> {
        let is_able = fstatfs(source)
            .is_ok_and(|found| u64::try_from(found.f_type).is_ok_and(|kind| ABLE.contains(&kind)));
        if !is_able {
            return Ok(Shortcut::NotHere);
        }
        let Ok(made) = File::options().write(true).create_new(true).open(target) else {
            return Ok(Shortcut::NotThis);
        };
        let answer = match ioctl_ficlone(&made, source) {
            Ok(()) => return Ok(Shortcut::Taken(made.metadata()?.len())),
            Err(Errno::OPNOTSUPP | Errno::XDEV | Errno::NOTTY) => Shortcut::NotHere,
            Err(_) => Shortcut::NotThis,
        };
        drop(made);
        fs::remove_file(target)?;
        Ok(answer)
    }
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "block cloning FFI")]

    use std::ffi::c_void;
    use std::fs::{self, File};
    use std::io;
    use std::mem::size_of;
    use std::os::windows::fs::MetadataExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_SPARSE_FILE, GetVolumeInformationByHandleW,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::{
        CHECKSUM_TYPE_NONE, DUPLICATE_EXTENTS_DATA, FSCTL_DUPLICATE_EXTENTS_TO_FILE,
        FSCTL_GET_INTEGRITY_INFORMATION, FSCTL_GET_INTEGRITY_INFORMATION_BUFFER,
        FSCTL_SET_INTEGRITY_INFORMATION, FSCTL_SET_INTEGRITY_INFORMATION_BUFFER,
    };
    use windows::Win32::System::SystemServices::FILE_SUPPORTS_BLOCK_REFCOUNTING;

    use super::Shortcut;
    use crate::win_util::to_io;

    /// How much is shared at a time: a multiple of every cluster size, and less than the 4 GB that are too
    /// much.
    const PIECE: u64 = 1 << 30;

    pub fn clone_file(source: &File, target: &Path) -> io::Result<Shortcut> {
        if !is_able(source) {
            return Ok(Shortcut::NotHere);
        }
        let made = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(target);
        let Ok(made) = made else {
            return Ok(Shortcut::NotThis);
        };
        let answer = if volume_of(source) == volume_of(&made) {
            match share(source, &made) {
                Ok(Some(length)) => return Ok(Shortcut::Taken(length)),
                Ok(None) | Err(_) => Shortcut::NotThis,
            }
        } else {
            Shortcut::NotHere
        };
        drop(made);
        fs::remove_file(target)?;
        Ok(answer)
    }

    /// Whether files of the volume that `file` is on can share blocks.
    fn is_able(file: &File) -> bool {
        volume_of(file).is_some_and(|(_, flags)| flags & FILE_SUPPORTS_BLOCK_REFCOUNTING != 0)
    }

    /// The number of the volume `file` is on, and what that can do.
    fn volume_of(file: &File) -> Option<(u32, u32)> {
        let (mut number, mut flags) = (0u32, 0u32);
        // SAFETY: the handle belongs to `file`, which stays open for the call, and `number` and `flags` are
        // writable `u32`s.
        let asked = unsafe {
            GetVolumeInformationByHandleW(
                HANDLE(file.as_raw_handle()),
                None,
                Some(&raw mut number),
                None,
                Some(&raw mut flags),
                None,
            )
        };
        asked.is_ok().then_some((number, flags))
    }

    /// Gives the empty file `made` the blocks of `source`, and tells how long it is then. `None` when the
    /// folder of `made` has the content of its files kept with checksums, which that of `source` has not:
    /// files share blocks only when they are alike in this, and it is not for a copy to end it.
    fn share(source: &File, made: &File) -> io::Result<Option<u64>> {
        let meta = source.metadata()?;
        if meta.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE.0 != 0 {
            crate::sparse::mark_sparse(made)?;
        }
        let (wanted, has) = (integrity_of(source)?, integrity_of(made)?);
        let none = u16::try_from(CHECKSUM_TYPE_NONE).unwrap_or_default();
        if has.ChecksumAlgorithm != none && wanted.ChecksumAlgorithm == none {
            return Ok(None);
        }
        if (wanted.ChecksumAlgorithm, wanted.Flags) != (has.ChecksumAlgorithm, has.Flags) {
            let same = FSCTL_SET_INTEGRITY_INFORMATION_BUFFER {
                ChecksumAlgorithm: wanted.ChecksumAlgorithm,
                Reserved: 0,
                Flags: wanted.Flags,
            };
            control(
                made,
                FSCTL_SET_INTEGRITY_INFORMATION,
                Some(&same),
                None::<&mut u8>,
            )?;
        }
        // Only whole clusters can be shared, and only as far as the file goes.
        let length = meta.len();
        let whole = length.next_multiple_of(u64::from(wanted.ClusterSizeInBytes.max(1)));
        made.set_len(whole)?;
        let mut at = 0;
        while at < whole {
            let size = PIECE.min(whole - at);
            let number = |n: u64| i64::try_from(n).map_err(|_| io::ErrorKind::FileTooLarge);
            let piece = DUPLICATE_EXTENTS_DATA {
                FileHandle: HANDLE(source.as_raw_handle()),
                SourceFileOffset: number(at)?,
                TargetFileOffset: number(at)?,
                ByteCount: number(size)?,
            };
            control(
                made,
                FSCTL_DUPLICATE_EXTENTS_TO_FILE,
                Some(&piece),
                None::<&mut u8>,
            )?;
            at += size;
        }
        made.set_len(length)?;
        Ok(Some(length))
    }

    fn integrity_of(file: &File) -> io::Result<FSCTL_GET_INTEGRITY_INFORMATION_BUFFER> {
        let mut found = FSCTL_GET_INTEGRITY_INFORMATION_BUFFER::default();
        control(
            file,
            FSCTL_GET_INTEGRITY_INFORMATION,
            None::<&u8>,
            Some(&mut found),
        )?;
        Ok(found)
    }

    /// Asks the file system to do `code` with `file`. What goes in and comes out are the plain structures
    /// that belong to that code.
    fn control<I, O>(
        file: &File,
        code: u32,
        given: Option<&I>,
        found: Option<&mut O>,
    ) -> io::Result<()> {
        let length = |has: bool, size: usize| {
            u32::try_from(if has { size } else { 0 }).map_err(|_| io::ErrorKind::InvalidInput)
        };
        let given_length = length(given.is_some(), size_of::<I>())?;
        let found_length = length(found.is_some(), size_of::<O>())?;
        let mut returned = 0u32;
        // SAFETY: the handle belongs to `file`, which stays open for the call. `given` is readable and
        // `found` writable for the length that is told with it, and `returned` is a writable count, which a
        // call without an `OVERLAPPED` needs.
        unsafe {
            DeviceIoControl(
                HANDLE(file.as_raw_handle()),
                code,
                given.map(|given| std::ptr::from_ref(given).cast::<c_void>()),
                given_length,
                found.map(|found| std::ptr::from_mut(found).cast::<c_void>()),
                found_length,
                Some(&raw mut returned),
                None,
            )
        }
        .map_err(|e| to_io(&e))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{Seek, SeekFrom, Write};
    use std::path::Path;

    use rf_core::VPath;

    use super::{Shortcut, clone_file};
    use crate::fileid::file_identity;

    fn v(path: &Path) -> VPath {
        VPath::local(path).unwrap()
    }

    /// A folder to try it in, and whether it is on a volume that is known to be able to: where
    /// `RF_TEST_CLONES` says, as CI does, or else wherever temporary files go.
    fn somewhere() -> (tempfile::TempDir, bool) {
        match std::env::var_os("RF_TEST_CLONES").filter(|able| !able.is_empty()) {
            Some(able) => (tempfile::tempdir_in(able).unwrap(), true),
            None => (tempfile::tempdir().unwrap(), false),
        }
    }

    fn content(length: usize) -> Vec<u8> {
        (0..length).map(|i| (i % 251).to_le_bytes()[0]).collect()
    }

    #[test]
    fn a_clone_has_the_content_and_goes_its_own_way() {
        let (dir, able) = somewhere();
        let (from, to) = (dir.path().join("a"), dir.path().join("b"));
        for length in [0, 1, 4096, 65_536, 3_000_001] {
            let content = content(length);
            fs::write(&from, &content).unwrap();
            let cloned = clone_file(&v(&from), &v(&to)).unwrap();
            if cloned == Shortcut::NotHere {
                assert!(!able, "{length}");
                assert!(!to.exists());
                continue;
            }
            assert_eq!(cloned, Shortcut::Taken(length as u64));
            assert!(fs::read(&to).unwrap() == content, "{length}");
            let mut file = fs::File::options().write(true).open(&to).unwrap();
            file.write_all(b"X").unwrap();
            drop(file);
            assert!(fs::read(&from).unwrap() == content, "{length}");
            assert_eq!(fs::read(&to).unwrap()[0], b'X');
            fs::remove_file(&to).unwrap();
        }
    }

    #[test]
    fn a_clone_never_replaces_a_file() {
        let (dir, able) = somewhere();
        let no = |from: &Path, to: &Path| {
            let cloned = clone_file(&v(from), &v(to)).unwrap();
            assert!(cloned == Shortcut::NotThis || (cloned == Shortcut::NotHere && !able));
        };
        let (from, to) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&from, "new").unwrap();
        fs::write(&to, "old").unwrap();
        no(&from, &to);
        assert_eq!(fs::read(&to).unwrap(), b"old");
        // Nor is there one of what is no file, or not there.
        for from in [dir.path().join("none"), dir.path().to_owned()] {
            let to = dir.path().join("c");
            no(&from, &to);
            assert!(!to.exists());
        }
    }

    /// From one volume to another there is none, and that is known for the next file.
    #[test]
    fn a_clone_is_on_the_volume_of_its_file() {
        let (dir, able) = somewhere();
        let elsewhere = tempfile::tempdir().unwrap();
        let volume = |path: &Path| file_identity(&v(path)).unwrap().0;
        if !able || volume(dir.path()) == volume(elsewhere.path()) {
            return;
        }
        let (from, to) = (dir.path().join("a"), elsewhere.path().join("b"));
        fs::write(&from, "content").unwrap();
        assert_eq!(clone_file(&v(&from), &v(&to)).unwrap(), Shortcut::NotHere);
        assert!(!to.exists());
    }

    /// The clone of a file that cannot be written to is finished like any copy, so it can be.
    #[test]
    fn a_clone_can_be_written_to() {
        let (dir, able) = somewhere();
        let (from, to) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&from, "content").unwrap();
        let mut permissions = fs::metadata(&from).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&from, permissions.clone()).unwrap();
        if clone_file(&v(&from), &v(&to)).unwrap() == Shortcut::Taken(7) {
            assert!(!fs::metadata(&to).unwrap().permissions().readonly());
            fs::write(&to, "other").unwrap();
        } else {
            assert!(!able);
        }
        #[expect(
            clippy::permissions_set_readonly_false,
            reason = "so that Windows can remove the folder"
        )]
        permissions.set_readonly(false);
        fs::set_permissions(&from, permissions).unwrap();
    }

    #[test]
    fn a_clone_of_a_file_with_holes_has_its_content() {
        let (dir, able) = somewhere();
        let (from, to) = (dir.path().join("a"), dir.path().join("b"));
        let mut file = fs::File::create(&from).unwrap();
        #[cfg(windows)]
        crate::sparse::mark_sparse(&file).unwrap();
        file.write_all(b"begin").unwrap();
        file.seek(SeekFrom::Start(5_000_000)).unwrap();
        file.write_all(b"end").unwrap();
        drop(file);
        let cloned = clone_file(&v(&from), &v(&to)).unwrap();
        if cloned == Shortcut::NotHere {
            assert!(!able);
        } else {
            assert_eq!(cloned, Shortcut::Taken(5_000_003));
            assert!(fs::read(&to).unwrap() == fs::read(&from).unwrap());
        }
    }
}
