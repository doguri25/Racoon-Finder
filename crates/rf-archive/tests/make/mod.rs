//! What the tests that make archives share.
#![allow(dead_code, reason = "each test program uses a part of it")]

use std::io::{self, Read};
use std::path::Path;
use std::time::{Duration, SystemTime};

use rf_core::{Entry, EntryKind, VPath};
use rf_vfs::{CancelToken, LocalProvider, MakeMode, PackHow, Packing, Provider};

use crate::common::provider;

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
