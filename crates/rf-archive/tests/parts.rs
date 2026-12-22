//! Archives that were cut into several files.

mod common;

use std::io::{Cursor, Write};
use std::path::Path;

use common::{at, gzip, kind, list, noise, provider, put, read, tree};
use rf_archive::ArchiveProvider;
use rf_core::{Error, ErrorKind, VPath};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// A zip of three files that do not get smaller, and one that is empty.
fn zip() -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (nth, name) in ["one", "sub/two", "three", "empty"].into_iter().enumerate() {
        zip.start_file(name, stored).expect("started");
        let len = [700, 900, 300, 0][nth];
        zip.write_all(&noise(3000)[nth * 100..][..len])
            .expect("written");
    }
    zip.finish().expect("made").into_inner()
}

/// Puts `bytes` into `dir` as files of `len` bytes, by the names that `name` gives, from 1 on.
fn cut(dir: &Path, bytes: &[u8], len: usize, name: impl Fn(usize) -> String) -> Vec<VPath> {
    let parts = bytes.chunks(len).enumerate();
    parts
        .map(|(nth, part)| put(dir, &name(nth + 1), part))
        .collect()
}

/// Whether the archive at `root` has the names of [`zip`].
fn check(p: &ArchiveProvider, root: &VPath) {
    let names = ["one", "sub/", "sub/two", "three", "empty"];
    assert_eq!(tree(p, root), names, "{root}");
}

/// The path that the error of `result` names.
fn named<T: std::fmt::Debug>(result: rf_core::Result<T>) -> (ErrorKind, String) {
    let error = result.expect_err("refused");
    let path = match &error {
        Error::Io { path, .. } => path.to_string(),
        _ => String::new(),
    };
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    (error.kind(), name.to_owned())
}

#[test]
fn numbered_parts_are_one_archive() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let parts = cut(dir.path(), &zip(), 500, |at| format!("사진.zip.{at:03}"));
    assert!(parts.len() > 3);
    // By any of them.
    for root in [&parts[0], &parts[2], &parts[parts.len() - 1]] {
        check(&p, root);
        let two = read(&p, &at(root, "sub/two")).expect("read");
        assert_eq!(two, noise(3000)[100..1000]);
    }
    // What is in it is told by its bytes, and a tar by the name without the number.
    let mut tar = tar::Builder::new(Vec::new());
    let mut head = tar::Header::new_gnu();
    head.set_size(2000);
    head.set_cksum();
    tar.append_data(&mut head, "in.bin", &*noise(2000))
        .expect("added");
    let packed = gzip(&tar.into_inner().expect("made"));
    let parts = cut(dir.path(), &packed, 900, |at| format!("a.tar.gz.{at:03}"));
    assert_eq!(tree(&p, &parts[0]), ["in.bin"]);
    let bytes = read(&p, &at(&parts[1], "in.bin")).expect("read");
    assert_eq!(bytes, noise(2000));
    let parts = cut(dir.path(), &zip(), 1500, |at| format!("plain.{at:03}"));
    check(&p, &parts[0]);
}

#[test]
fn a_part_that_is_not_there_is_named() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let parts = cut(dir.path(), &zip(), 500, |at| format!("a.zip.{at:03}"));
    let gone = |name: &str| std::fs::rename(dir.path().join(name), dir.path().join("away"));
    let back = |name: &str| std::fs::rename(dir.path().join("away"), dir.path().join(name));
    let last = format!("a.zip.{:03}", parts.len());
    for name in ["a.zip.002", "a.zip.001", &last] {
        gone(name).expect("renamed");
        // Another provider: this one would know them for a while.
        let p = provider(dir.path());
        let found = named(list(&p, &parts[2]));
        assert_eq!(found, (ErrorKind::PartMissing, name.to_owned()));
        back(name).expect("renamed");
    }
    check(&p, &parts[2]);
    // Only the first one was brought.
    let alone = put(dir.path(), "b.zip.001", &zip()[..500]);
    let found = named(list(&p, &alone));
    assert_eq!(found, (ErrorKind::PartMissing, "b.zip.002".to_owned()));
    // A file with a number that is no part of anything.
    let other = put(dir.path(), "notes.001", b"just text");
    assert_eq!(kind(list(&p, &other)), ErrorKind::Unsupported);
}

#[test]
fn a_part_that_changed_is_seen() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let parts = cut(dir.path(), &zip(), 900, |at| format!("a.zip.{at:03}"));
    let one = at(&parts[0], "one");
    assert_eq!(read(&p, &one).expect("read").len(), 700);
    let second = dir.path().join("a.zip.002");
    std::fs::write(&second, b"another").expect("written");
    let bytes = read(&p, &at(&parts[0], "sub/two"));
    assert_eq!(kind(bytes), ErrorKind::ArchiveChanged);
}

/// Cuts `zip` as a program does that writes a split one: behind a mark, with what each part says of
/// the others. `at` is where the parts end.
fn split(zip: &[u8], at: [usize; 2]) -> [Vec<u8>; 3] {
    let mut whole = b"PK\x07\x08".to_vec();
    whole.extend(zip);
    let place = |from: usize| {
        let part = at.iter().filter(|&&end| end <= from).count();
        let start = part.checked_sub(1).map_or(0, |before| at[before]);
        (part, u32::try_from(from - start).expect("small"))
    };
    let number = |bytes: &[u8], at: usize| {
        let number = u32::from_le_bytes(*bytes[at..].first_chunk().expect("a number"));
        usize::try_from(number).expect("small")
    };
    let end = whole.len() - 22;
    let list = number(&whole, end + 16) + 4;
    let mut head = list;
    while head < end {
        let (part, from) = place(number(&whole, head + 42) + 4);
        whole[head + 34] = u8::try_from(part).expect("small");
        whole[head + 42..head + 46].copy_from_slice(&from.to_le_bytes());
        let len = |at: usize| usize::from(whole[head + at]);
        head += 46 + len(28) + len(30) + len(32);
    }
    let (part, from) = place(list);
    whole[end + 4] = 2;
    whole[end + 6] = u8::try_from(part).expect("small");
    whole[end + 16..end + 20].copy_from_slice(&from.to_le_bytes());
    [
        whole[..at[0]].to_vec(),
        whole[at[0]..at[1]].to_vec(),
        whole[at[1]..].to_vec(),
    ]
}

#[test]
fn a_split_zip_reads() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let zip = zip();
    let names = [["a.z01", "a.z02", "a.zip"], ["B.Z01", "B.Z02", "B.ZIP"]];
    // The list is in the last part, and is cut in two itself.
    for (names, at_all) in names.iter().zip([[800, 1600], [1000, zip.len() - 100]]) {
        let parts = split(&zip, at_all);
        let roots: Vec<_> = (0..3)
            .map(|nth| put(dir.path(), names[nth], &parts[nth]))
            .collect();
        for root in &roots {
            check(&p, root);
            for (name, from, len) in [("one", 0, 700), ("sub/two", 100, 900), ("three", 200, 300)] {
                let bytes = read(&p, &at(root, name)).expect("read");
                assert_eq!(bytes, noise(3000)[from..from + len], "{name}");
            }
        }
    }
    for (gone, by) in [("a.z02", "a.zip"), ("a.z01", "a.zip"), ("a.zip", "a.z01")] {
        let bytes = std::fs::read(dir.path().join(gone)).expect("there");
        std::fs::remove_file(dir.path().join(gone)).expect("gone");
        let root = VPath::archive(&VPath::local(dir.path().join(by)).expect("a path"));
        let found = named(list(&provider(dir.path()), &root));
        assert_eq!(found, (ErrorKind::PartMissing, gone.to_owned()));
        put(dir.path(), gone, &bytes);
    }
}
