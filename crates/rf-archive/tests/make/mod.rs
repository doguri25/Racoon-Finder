//! What the tests that make archives share.
#![allow(dead_code, reason = "each test program uses a part of it")]

use std::io::{self, Read};
use std::path::Path;
use std::time::{Duration, SystemTime};

use rf_archive::ArchiveProvider;
use rf_core::{Entry, EntryKind, Result, VPath};
use rf_vfs::{CancelToken, Changes, LocalProvider, MakeMode, PackHow, Packing, Provider};

use crate::common::{at, provider};

/// A new archive `name` in `dir`, and its root.
pub fn begin(dir: &Path, name: &str, how: &PackHow) -> (Box<dyn Packing>, VPath) {
    let file = VPath::local(dir.join(name)).expect("a path");
    let into = LocalProvider::new().open_make(&file, MakeMode::New);
    let packing = provider(dir).pack(into.expect("made"), how, &CancelToken::new());
    (packing.expect("begun"), VPath::archive(&file))
}

pub fn end(packing: Box<dyn Packing>) {
    packing
        .finish()
        .expect("written")
        .finish()
        .expect("on the disk");
}

pub fn path(name: &str) -> Vec<String> {
    name.split('/').map(str::to_owned).collect()
}

pub fn entry(name: &str, kind: EntryKind, size: usize) -> Entry {
    let mut entry = Entry::new(name.rsplit('/').next().expect("a name"), kind);
    entry.size = size as u64;
    entry.modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_001));
    entry
}

pub fn dir(packing: &mut dyn Packing, name: &str) {
    let entry = entry(name, EntryKind::Dir, 0);
    packing.dir(&path(name), &entry).expect("written");
}

pub fn file(packing: &mut dyn Packing, name: &str, bytes: &[u8]) {
    let entry = entry(name, EntryKind::File, bytes.len());
    packing
        .file(&path(name), &entry, None, &mut { bytes })
        .expect("written");
}

pub fn gone(root: &VPath, names: &[&str]) -> Changes {
    Changes {
        gone: names.iter().map(|name| at(root, name)).collect(),
        ..Changes::default()
    }
}

pub fn renamed(root: &VPath, names: &[(&str, &str)]) -> Changes {
    let renamed = names
        .iter()
        .map(|(from, to)| (at(root, from), at(root, to)));
    Changes {
        renamed: renamed.collect(),
        ..Changes::default()
    }
}

pub fn adding() -> Changes {
    Changes {
        adds: true,
        ..Changes::default()
    }
}

/// Starts the change of the archive with the root `root`, in the file `new` of `dir`.
pub fn again(
    p: &ArchiveProvider,
    dir: &Path,
    root: &VPath,
    changes: &Changes,
) -> Result<Box<dyn Packing>> {
    let new = VPath::local(dir.join("new")).expect("a path");
    let _ = std::fs::remove_file(dir.join("new"));
    let into = LocalProvider::new().open_make(&new, MakeMode::New)?;
    let mut moved = 0;
    let packing = p.repack(root, into, changes, &CancelToken::new(), &mut |bytes| {
        moved += bytes;
    });
    if packing.is_ok() {
        let size = p.packed_size(root).expect("known");
        assert!(moved <= size, "{moved} of {size}");
    }
    packing
}

/// Changes the archive with the root `root` and nothing more, and gives the bytes of the new one,
/// which goes in its place.
pub fn change(p: &ArchiveProvider, dir: &Path, root: &VPath, changes: &Changes) -> Vec<u8> {
    end(again(p, dir, root, changes).expect("begun"));
    replace(p, dir, root)
}

pub fn replace(p: &ArchiveProvider, dir: &Path, root: &VPath) -> Vec<u8> {
    let file = root.holder().expect("a file");
    std::fs::rename(dir.join("new"), file.as_local().expect("of a disk")).expect("in place");
    p.repacked(root);
    std::fs::read(file.as_local().expect("of a disk")).expect("there")
}

/// Gives `left` bytes, and an error after them.
pub struct Breaks {
    pub left: usize,
}

impl Read for Breaks {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let len = buf.len().min(self.left);
        buf[..len].fill(b'x');
        self.left -= len;
        Ok(len)
    }
}
