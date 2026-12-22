//! Cabinets of Windows. The files are ones of libarchive's own tests (`tests/data/README.md`), and
//! ones made here.

mod common;

use common::{at, data, kind, list, provider, put, read, take, tree};
use rf_core::{Attributes, ErrorKind};
use rf_vfs::Provider;

/// A cabinet of one folder with `files`, each with where it is said to start and to be how long.
fn cabinet(way: u16, blocks: &[(&[u8], usize)], files: &[(&str, u32, u32, u16)]) -> Vec<u8> {
    let mut list = Vec::new();
    for (name, from, len, folder) in files {
        list.extend(len.to_le_bytes());
        list.extend(from.to_le_bytes());
        // The fifth of March 2024 at 13:14:16, read-only.
        for number in [
            *folder,
            (44 << 9) | (3 << 5) | 5,
            (13 << 11) | (14 << 5) | 8,
            1,
        ] {
            list.extend(number.to_le_bytes());
        }
        list.extend(name.as_bytes());
        list.push(0);
    }
    let small = |len: usize| u16::try_from(len).expect("short").to_le_bytes();
    let mut cab = b"MSCF".to_vec();
    cab.resize(16, 0);
    cab.extend(44_u32.to_le_bytes());
    cab.extend([0, 0, 0, 0, 3, 1, 1, 0]);
    cab.extend(small(files.len()));
    cab.resize(36, 0);
    let first = u32::try_from(44 + list.len()).expect("short");
    cab.extend(first.to_le_bytes());
    cab.extend(small(blocks.len()));
    cab.extend(way.to_le_bytes());
    cab.extend(list);
    for (packed, len) in blocks {
        cab.extend([0; 4]);
        cab.extend(small(packed.len()));
        cab.extend(small(*len));
        cab.extend(*packed);
    }
    cab
}

#[test]
fn a_cab_of_each_way_reads() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    for name in ["stored", "mszip", "lzx"] {
        let root = take(dir.path(), &format!("cab/{name}.cab"));
        let mut names = vec!["empty", "dir1/", "dir1/file1", "dir2/", "dir2/file2"];
        if name != "stored" {
            names.insert(1, "zero");
            let zeros = read(&p, &at(&root, "zero")).expect("read");
            assert!(zeros == vec![0; 33_000], "{name}: more than a block");
        }
        assert_eq!(tree(&p, &root), names, "{name}");
        for (path, len, sum) in [
            ("dir1/file1", 60, 0x0fde_1daa),
            ("dir2/file2", 78, 0x8204_9b62),
            ("empty", 0, 0),
        ] {
            let bytes = read(&p, &at(&root, path)).expect("read");
            assert_eq!((bytes.len(), crc32fast::hash(&bytes)), (len, sum), "{path}");
        }
    }
}

#[test]
fn a_cab_says_when_and_what_its_files_are() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let root = take(dir.path(), "cab/cp932.cab");
    assert_eq!(
        tree(&p, &root),
        ["表だよ/", "表だよ/漢字.txt", "表だよ/一覧表.txt"]
    );
    let cab = cabinet(0, &[(b"abcdef", 6)], &[("one.txt", 0, 6, 0)]);
    let root = put(dir.path(), "a.cab", &cab);
    let entry = p.stat(&at(&root, "one.txt")).expect("there");
    assert!(entry.attributes.contains(Attributes::READONLY));
    assert!(entry.modified.is_some());
}

#[test]
fn files_in_any_order_are_found() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let files = [
        ("last", 4, 2, 0),
        ("first", 0, 4, 0),
        ("both", 1, 4, 0),
        ("not", 0, 2, 0xffff),
    ];
    let cab = cabinet(0, &[(b"abc", 3), (b"def", 3)], &files);
    let root = put(dir.path(), "a.cab", &cab);
    for (name, bytes) in [
        ("last", b"ef".as_slice()),
        ("first", b"abcd"),
        ("both", b"bcde"),
    ] {
        assert_eq!(read(&p, &at(&root, name)).expect("read"), bytes, "{name}");
    }
    let elsewhere = read(&p, &at(&root, "not"));
    assert_eq!(
        kind(elsewhere),
        ErrorKind::Unsupported,
        "in the next one too"
    );
}

#[test]
fn a_damaged_cab_is_refused() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let good = std::fs::read(data("cab/mszip.cab")).expect("it comes with the tests");
    let mut bad = good.clone();
    *bad.last_mut().expect("bytes") ^= 1;
    let root = put(dir.path(), "sum.cab", &bad);
    assert_eq!(kind(read(&p, &at(&root, "zero"))), ErrorKind::Damaged);
    let root = put(dir.path(), "short.cab", &good[..70]);
    assert_eq!(kind(list(&p, &root)), ErrorKind::Damaged);
    // Less than the list says, a folder that is not there, and a way nobody knows.
    let cabs = [
        (
            cabinet(0, &[(b"abc", 3)], &[("a", 0, 6, 0)]),
            ErrorKind::Damaged,
        ),
        (
            cabinet(0, &[(b"abc", 3)], &[("a", 9, 1, 0)]),
            ErrorKind::Damaged,
        ),
        (
            cabinet(0, &[(b"abc", 4)], &[("a", 0, 3, 0)]),
            ErrorKind::Damaged,
        ),
        (
            cabinet(1, &[(b"abc", 3)], &[("a", 0, 3, 0)]),
            ErrorKind::Damaged,
        ),
        (
            cabinet(0x0703, &[(b"abc", 3)], &[("a", 0, 3, 0)]),
            ErrorKind::Damaged,
        ),
        (
            cabinet(2, &[(b"abc", 3)], &[("a", 0, 3, 0)]),
            ErrorKind::Unsupported,
        ),
        (
            cabinet(0, &[(b"abc", 0)], &[("a", 0, 3, 0)]),
            ErrorKind::Unsupported,
        ),
    ];
    for (at_all, (cab, expected)) in cabs.iter().enumerate() {
        let root = put(dir.path(), &format!("{at_all}.cab"), cab);
        assert_eq!(kind(read(&p, &at(&root, "a"))), *expected, "{at_all}");
    }
    let root = put(dir.path(), "f.cab", &cabinet(0, &[], &[("a", 0, 0, 1)]));
    assert_eq!(kind(list(&p, &root)), ErrorKind::Damaged);
}

/// Bytes nobody packed, without the sum that tells: they give an error or something, and end.
#[test]
fn no_bytes_of_lzx_make_it_fail() {
    let dir = tempfile::tempdir().expect("a folder");
    let good = std::fs::read(data("cab/lzx.cab")).expect("it comes with the tests");
    // Two blocks hold the 33138 bytes, and end the file.
    let first = usize::try_from(u32::from_le_bytes(
        *good[36..].first_chunk().expect("a folder"),
    ))
    .expect("small");
    let packed = usize::from(u16::from_le_bytes([good[first + 4], good[first + 5]]));
    let second = first + 8 + packed;
    for from in (first + 8..second).chain(second + 8..good.len()) {
        for change in [0x01, 0x80, 0xff] {
            let mut bad = good.clone();
            bad[first..first + 4].fill(0);
            bad[second..second + 4].fill(0);
            bad[from] ^= change;
            let root = put(dir.path(), "a.cab", &bad);
            // A new one each time: it would not look at the file again so soon.
            let p = provider(dir.path());
            for name in ["zero", "dir2/file2"] {
                if let Err(error) = read(&p, &at(&root, name)) {
                    assert_eq!(error.kind(), ErrorKind::Damaged, "{from} {change}");
                }
            }
        }
    }
}
