//! Tars this app makes, plain and packed, read again by it.

mod common;
mod make;

use std::io;
use std::time::{Duration, SystemTime};

use common::{at, noise, provider, read, tree};
use make::{Breaks, begin, dir, end, entry, file, path};
use rf_core::EntryKind;
use rf_vfs::{LinkTarget, PackError, PackFormat, PackHow, Provider, Strength};

const TARS: [PackFormat; 4] = [
    PackFormat::Tar,
    PackFormat::TarGz,
    PackFormat::TarXz,
    PackFormat::TarZst,
];

fn how(format: PackFormat) -> PackHow {
    PackHow {
        format,
        ..PackHow::default()
    }
}

fn name(format: PackFormat) -> String {
    format!("a.{}", format.ending())
}

#[test]
fn each_tar_reads_back() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let large = noise(5 << 20);
    for format in TARS {
        let (mut to, root) = begin(work.path(), &name(format), &how(format));
        dir(&mut *to, "사진");
        dir(&mut *to, "사진/빈 폴더");
        file(&mut *to, "사진/여름.txt", b"summer");
        let run = entry("run.sh", EntryKind::File, 5);
        to.file(&path("run.sh"), &run, Some(0o755), &mut &b"#!/sh"[..])
            .expect("written");
        file(&mut *to, "large", &large);
        let link = entry("link", EntryKind::Symlink, 0);
        let target = LinkTarget {
            target: "사진/여름.txt".into(),
            is_dir: false,
        };
        to.link(&path("link"), &link, &target).expect("written");
        file(&mut *to, "none", b"");
        end(to);
        assert_eq!(
            tree(&p, &root),
            [
                "사진/",
                "사진/빈 폴더/",
                "사진/여름.txt",
                "run.sh",
                "large",
                "link",
                "none"
            ],
            "{format:?}"
        );
        assert_eq!(
            read(&p, &at(&root, "사진/여름.txt")).expect("read"),
            b"summer"
        );
        assert_eq!(read(&p, &at(&root, "link")).expect("read"), b"summer");
        assert_eq!(read(&p, &at(&root, "none")).expect("read"), b"");
        assert!(read(&p, &at(&root, "large")).expect("read") == large);
        for item in ["사진", "사진/여름.txt", "run.sh", "link", "large"] {
            let there = p.stat(&at(&root, item)).expect("there");
            assert_eq!(there.modified, run.modified, "{format:?} {item}");
        }
        assert_eq!(p.extras(&at(&root, "run.sh")).mode, Some(0o755));
    }
}

#[test]
fn each_strength_reads_back() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let text = b"the quick brown fox ".repeat(10_000);
    for format in [PackFormat::TarGz, PackFormat::TarXz] {
        for strength in [
            Strength::Store,
            Strength::Fast,
            Strength::Normal,
            Strength::Best,
        ] {
            let how = PackHow {
                strength,
                ..how(format)
            };
            let name = format!("{strength:?}.{}", format.ending());
            let (mut to, root) = begin(work.path(), &name, &how);
            file(&mut *to, "a.txt", &text);
            end(to);
            assert!(read(&p, &at(&root, "a.txt")).expect("read") == text);
        }
    }
}

#[test]
fn a_long_name_in_a_tar_reads_back() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let (mut to, root) = begin(work.path(), "a.tar", &how(PackFormat::Tar));
    // Around the 100 bytes of a header, and where the length of a note gets one more digit.
    let names: Vec<String> = [99, 100, 101, 85, 86, 87, 88, 89, 200]
        .iter()
        .map(|&len| "n".repeat(len))
        .chain([30, 33, 34, 80].iter().map(|&len| "가".repeat(len)))
        .collect();
    for name in &names {
        file(&mut *to, name, name.as_bytes());
    }
    let long = entry("link", EntryKind::Symlink, 0);
    let target = LinkTarget {
        target: names[8].clone().into(),
        is_dir: false,
    };
    to.link(&path("link"), &long, &target).expect("written");
    end(to);
    for name in &names {
        let bytes = read(&p, &at(&root, name)).expect("read");
        assert_eq!(bytes, name.as_bytes());
    }
    let link = p.read_link(&at(&root, "link")).expect("a link");
    assert_eq!(link.target, target.target);
    assert_eq!(tree(&p, &root).len(), names.len() + 1);
}

#[test]
fn a_time_before_1970_reads_back() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let (mut to, root) = begin(work.path(), "a.tar", &how(PackFormat::Tar));
    let mut old = entry("old", EntryKind::File, 0);
    old.modified = SystemTime::UNIX_EPOCH.checked_sub(Duration::from_hours(24));
    to.file(&path("old"), &old, None, &mut io::empty())
        .expect("written");
    end(to);
    let there = p.stat(&at(&root, "old")).expect("there");
    assert_eq!(there.modified, old.modified);
}

/// The size is in front of a file: one that is shorter than was said, or cannot be read to its end,
/// goes again.
#[test]
fn a_file_that_shrank_leaves_no_trace_in_a_tar() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let large = noise(5 << 20);
    for format in TARS {
        let (mut to, root) = begin(work.path(), &name(format), &how(format));
        let bad = entry("bad", EntryKind::File, 6 << 20);
        let shrank = |to: &mut dyn rf_vfs::Packing| {
            let failed = to.file(&path("bad"), &bad, None, &mut &large[..]);
            let Err(PackError::Item(error)) = failed else {
                panic!("{failed:?}");
            };
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        };
        shrank(&mut *to);
        file(&mut *to, "first", b"first");
        shrank(&mut *to);
        let failed = to.file(&path("bad"), &bad, None, &mut Breaks { left: 5 << 20 });
        assert!(matches!(failed, Err(PackError::Item(_))));
        file(&mut *to, "large", &large);
        file(&mut *to, "last", b"last");
        shrank(&mut *to);
        end(to);
        assert_eq!(tree(&p, &root), ["first", "large", "last"], "{format:?}");
        assert_eq!(read(&p, &at(&root, "first")).expect("read"), b"first");
        assert_eq!(read(&p, &at(&root, "last")).expect("read"), b"last");
        assert!(read(&p, &at(&root, "large")).expect("read") == large);
    }
}

/// A small one has the size it has when it is read; a large one the size that was said, or it would
/// not end while something is added to it.
#[test]
fn a_file_that_grew_is_read_as_it_was() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let (mut to, root) = begin(work.path(), "a.tar", &how(PackFormat::Tar));
    let bytes = noise(6 << 20);
    for (name, said, there) in [
        ("small", 10, 1_000),
        ("shorter", 1_000, 10),
        ("large", 5 << 20, 6 << 20),
    ] {
        let entry = entry(name, EntryKind::File, said);
        to.file(&path(name), &entry, None, &mut &bytes[..there])
            .expect("written");
    }
    end(to);
    for (name, size) in [("small", 1_000), ("shorter", 10), ("large", 5 << 20)] {
        assert!(read(&p, &at(&root, name)).expect("read") == bytes[..size]);
    }
}
