//! What the archive tests share.
#![allow(dead_code, reason = "each test program uses a part of it")]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use rf_archive::ArchiveProvider;
use rf_core::{Entry, EntryKind, ErrorKind, Result, VPath};
use rf_vfs::{CancelToken, Provider};

/// A provider that keeps its files in `dir`.
pub fn provider(dir: &Path) -> ArchiveProvider {
    ArchiveProvider::new(dir.to_path_buf())
}

/// The file `name` in `dir` with `bytes` in it, and the root of the archive it is.
pub fn put(dir: &Path, name: &str, bytes: &[u8]) -> VPath {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("written");
    VPath::archive(&VPath::local(path).expect("a path"))
}

/// The item at `path` (names parted by `/`) under `root`.
pub fn at(root: &VPath, path: &str) -> VPath {
    path.split('/')
        .fold(root.clone(), |at, name| at.join(name).expect("a name"))
}

pub fn list(p: &ArchiveProvider, dir: &VPath) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    p.list(dir, &CancelToken::new(), &mut |batch| entries.extend(batch))?;
    Ok(entries)
}

/// Every path under `dir`, in the order they are listed, a folder's with a `/`.
pub fn tree(p: &ArchiveProvider, dir: &VPath) -> Vec<String> {
    fn walk(p: &ArchiveProvider, dir: &VPath, at: &str, out: &mut Vec<String>) {
        for entry in list(p, dir).expect("listed") {
            let name = entry.name.to_str().expect("text");
            let path = format!("{at}{name}");
            if entry.kind == EntryKind::Dir {
                let path = path + "/";
                out.push(path.clone());
                walk(p, &dir.join(name).expect("a name"), &path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(p, dir, "", &mut out);
    out
}

pub fn read(p: &ArchiveProvider, path: &VPath) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    p.open_read(path)?
        .read_to_end(&mut bytes)
        .map_err(|error| rf_core::Error::io("read", path.clone(), error))?;
    Ok(bytes)
}

/// What kind of error `result` is.
pub fn kind<T: std::fmt::Debug>(result: Result<T>) -> ErrorKind {
    result.expect_err("refused").kind()
}

/// The file `name` of the ones the tests come with.
pub fn data(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    dir.join(name)
}

/// The file `name` of the ones the tests come with, copied into `dir`, and the root of the archive
/// it is.
pub fn take(dir: &Path, name: &str) -> VPath {
    let bytes = std::fs::read(data(name)).expect("it comes with the tests");
    let name = name.rsplit('/').next().expect("a name");
    put(dir, name, &bytes)
}

/// Bytes that no packing makes small, the same each time.
pub fn noise(len: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        })
        .collect()
}

pub fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut to = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    to.write_all(bytes).expect("packed");
    to.finish().expect("packed")
}
