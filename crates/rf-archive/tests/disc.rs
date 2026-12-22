//! Images of discs. The files are ones of libarchive's own tests and ones that `genisoimage` made
//! (`tests/data/README.md`); the one of a newer UDF is made here.

mod common;

use std::io::Read;
use std::path::Path;
use std::time::{Duration, SystemTime};

use common::{at, data, kind, list, noise, provider, put, read, tree};
use rf_core::{Attributes, EntryKind, ErrorKind, VPath};
use rf_vfs::Provider;

/// The image `name` as it is unpacked.
fn image(name: &str) -> Vec<u8> {
    let packed = std::fs::read(data(&format!("disc/{name}.gz"))).expect("it comes with the tests");
    let mut bytes = Vec::new();
    flate2::read::GzDecoder::new(&*packed)
        .read_to_end(&mut bytes)
        .expect("unpacked");
    bytes
}

fn take(dir: &Path, name: &str) -> VPath {
    put(dir, name, &image(name))
}

fn after_1970(seconds: u64) -> Option<SystemTime> {
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
}

#[test]
fn an_iso_shows_its_joliet_or_rock_ridge_names() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let root = take(dir.path(), "joliet_long.iso");
    let long = "1234567890".repeat(10);
    assert_eq!(
        tree(&p, &root),
        [
            format!("{long}dir/"),
            format!("{long}123"),
            "hardlink".to_owned()
        ]
    );
    let file = at(&root, &format!("{long}123"));
    assert_eq!(read(&p, &file).expect("read"), b"hello\n");

    let root = take(dir.path(), "xorriso.iso");
    let names = [
        "dir/",
        "dir/file2",
        "dir/file3",
        "dir2/",
        "dir2/file4",
        "empty",
        "file",
        "hardlink",
        "symlink",
    ];
    assert_eq!(tree(&p, &root), names);
    let link = p.stat(&at(&root, "symlink")).expect("there");
    assert_eq!(link.kind, EntryKind::Symlink);
    assert_eq!(
        read(&p, &at(&root, "symlink")).expect("followed"),
        b"hello\n"
    );
    let file = p.stat(&at(&root, "file")).expect("there");
    assert_eq!((file.size, file.modified), (6, after_1970(86_401)));

    // Its names go on elsewhere on the disc.
    let root = take(dir.path(), "rockridge_ce.iso");
    let names: Vec<_> = tree(&p, &root)
        .into_iter()
        .filter(|name| name.starts_with("aaa"))
        .collect();
    assert_eq!(names.len(), 3);
    for name in names {
        assert!(name.len() >= 149, "{name}");
        assert_eq!(read(&p, &at(&root, &name)).expect("read").len(), 4090);
        // Nothing on a disc can be written to; a copy of it can.
        let mode = p.extras(&at(&root, &name)).mode.expect("it says so");
        assert_eq!(mode & 0o222, 0o222, "{mode:o}");
    }
}

#[test]
fn a_folder_that_was_moved_is_where_it_was() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let root = take(dir.path(), "deep.iso");
    let deep = "1/2/3/4/5/6/7/8/9/10/file.txt";
    assert_eq!(read(&p, &at(&root, deep)).expect("read"), b"deep");
    assert_eq!(read(&p, &at(&root, "1/file.txt")).expect("read"), b"high");
    assert_eq!(tree(&p, &root).len(), 12, "and nothing else");
}

#[test]
fn a_file_over_many_extents_reads() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let root = take(dir.path(), "multi_extent.iso");
    let bytes = read(&p, &at(&root, "file")).expect("read");
    assert_eq!(
        (bytes.len(), crc32fast::hash(&bytes)),
        (262_280, 0x34db_385d)
    );
    let entry = p.stat(&at(&root, "file")).expect("there");
    assert_eq!(entry.size, 262_280);
}

#[test]
fn what_is_packed_on_the_disc_is_listed_and_refused() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let root = take(dir.path(), "zisofs.iso");
    let entry = p.stat(&at(&root, "file")).expect("there");
    assert!(entry.size > 0);
    assert_eq!(kind(read(&p, &at(&root, "file"))), ErrorKind::Unsupported);
}

#[test]
fn a_loop_of_folders_ends() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut disc = image("xorriso.iso");
    // The place and the length of the first folder, for the one of the folder `DIR` in it.
    let first: [u8; 16] = *disc[0x8000 + 156 + 2..].first_chunk().expect("a disc");
    let named = disc
        .windows(4)
        .position(|bytes| bytes == b"\x03DIR")
        .expect("a folder");
    disc[named - 30..named - 14].copy_from_slice(&first);
    let root = put(dir.path(), "loop.iso", &disc);
    let names = tree(&p, &root);
    assert!(names.contains(&"dir/".to_owned()), "{names:?}");
    assert!(names.len() < 12, "{names:?}");
}

#[test]
fn a_disc_that_ends_early_is_damaged() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let disc = image("xorriso.iso");
    for (name, len) in [("a.iso", 0x8800), ("b.iso", 0x9000)] {
        let root = put(dir.path(), name, &disc[..len]);
        assert_eq!(kind(list(&p, &root)), ErrorKind::Damaged, "{name}");
    }
}

#[test]
fn a_disc_with_both_shows_its_udf_names() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let root = take(dir.path(), "udf.iso");
    let names = [
        "empty",
        "zeros.bin",
        "보고서/",
        "보고서/2026년/",
        "보고서/2026년/이름이 긴 파일입니다.txt",
    ];
    let mut found = tree(&p, &root);
    found.sort();
    assert_eq!(found, names);
    let text = read(&p, &at(&root, names[4])).expect("read");
    assert_eq!(text, "한글 내용".as_bytes());
    assert_eq!(read(&p, &at(&root, "zeros.bin")).expect("read"), [0; 5000]);
    assert_eq!(read(&p, &at(&root, "empty")).expect("read"), b"");
    assert!(
        p.stat(&at(&root, "empty"))
            .expect("there")
            .modified
            .is_some()
    );
}

/// A disc of UDF 2.01, whose blocks are written here one by one.
struct Udf(Vec<u8>);

const BLOCK: usize = 2048;
/// The first block of the partition.
const PARTITION: usize = 260;

impl Udf {
    fn new() -> Udf {
        let mut disc = Udf(vec![0; (PARTITION + 40) * BLOCK]);
        for (nth, name) in ["BEA01", "NSR03", "TEA01"].into_iter().enumerate() {
            disc.put((16 + nth) * BLOCK + 1, name.as_bytes());
        }
        let anchor = [3 * 2048_u32, 32].map(u32::to_le_bytes).concat();
        disc.said(256, 2, &[(16, &anchor)]);
        let start = u32::try_from(PARTITION).expect("small").to_le_bytes();
        disc.said(32, 5, &[(188, &start)]);
        let map = [1, 6, 1, 0, 0, 0];
        let one = 1_u32.to_le_bytes();
        disc.said(
            33,
            6,
            &[(212, &2048_u32.to_le_bytes()), (268, &one), (440, &map)],
        );
        disc.said(34, 8, &[]);
        // The first folder is what block 1 says.
        disc.said(PARTITION, 256, &[(404, &one)]);
        disc
    }

    fn put(&mut self, at: usize, bytes: &[u8]) {
        self.0[at..at + bytes.len()].copy_from_slice(bytes);
    }

    /// Writes the block `at`, which says what `kind` is a number for: `fields`, by where they are.
    fn said(&mut self, at: usize, kind: u16, fields: &[(usize, &[u8])]) {
        let start = at * BLOCK;
        self.put(start, &kind.to_le_bytes());
        for (from, bytes) in fields {
            self.put(start + from, bytes);
        }
        self.0[start + 4] = sum(&self.0[start..start + 16]);
    }

    /// Writes what block `at` of the partition says of a file: `pieces` in the way `way`.
    fn file(&mut self, at: usize, kind: u8, size: u64, way: u8, pieces: &[u8]) {
        // The seventh of March 2024, 01:02:03.040506, nine hours east.
        let mut time = 0x121c_u16.to_le_bytes().to_vec();
        time.extend(2024_u16.to_le_bytes());
        time.extend([3, 7, 1, 2, 3, 4, 5, 6]);
        let len = u32::try_from(pieces.len()).expect("small").to_le_bytes();
        let fields: [(usize, &[u8]); 6] = [
            (27, &[kind]),
            (34, &[way]),
            (56, &size.to_le_bytes()),
            (92, &time),
            (212, &len),
            (216, pieces),
        ];
        self.said(PARTITION + at, 266, &fields);
    }
}

fn sum(head: &[u8]) -> u8 {
    head.iter().fold(0, |sum, &byte| sum.wrapping_add(byte))
}

/// What a folder says of a file.
fn name_of(is: u8, block: u32, name: &str) -> Vec<u8> {
    let mut said = vec![0; 38];
    said[..2].copy_from_slice(&257_u16.to_le_bytes());
    said[18] = is;
    said[24..28].copy_from_slice(&block.to_le_bytes());
    if !name.is_empty() {
        let letters: Vec<u8> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
        said[19] = u8::try_from(letters.len() + 1).expect("short");
        said.push(16);
        said.extend(letters);
    }
    said[4] = sum(&said[..16]);
    said.resize(said.len().next_multiple_of(4), 0);
    said
}

/// A piece of a file: how it is (0 written, 2 not there, 3 more pieces), its length and its block.
fn piece(how: u32, len: u32, block: u32) -> Vec<u8> {
    [how << 30 | len, block].map(u32::to_le_bytes).concat()
}

#[test]
fn a_newer_udf_reads() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut disc = Udf::new();
    let folder = [
        name_of(0x0a, 1, ""),
        name_of(0, 2, "안에.txt"),
        name_of(0x04, 2, "deleted.txt"),
        name_of(1, 3, "pieces.bin"),
        // The folder itself.
        name_of(0x02, 1, "loop"),
        name_of(0, 5, "short.bin"),
    ]
    .concat();
    disc.file(1, 4, folder.len() as u64, 3, &folder);
    disc.file(2, 5, 6, 3, b"inside");
    let bytes = noise(3000);
    let pieces = [piece(0, 2048, 10), piece(2, 4096, 0), piece(3, 2048, 4)].concat();
    disc.file(3, 5, 2048 + 4096 + 952, 0, &pieces);
    let more = piece(0, 952, 12);
    disc.said(
        PARTITION + 4,
        258,
        &[(20, &8_u32.to_le_bytes()), (24, &more)],
    );
    disc.put((PARTITION + 10) * BLOCK, &bytes[..2048]);
    disc.put((PARTITION + 12) * BLOCK, &bytes[2048..]);
    // It says to have more than its pieces have.
    disc.file(5, 5, 5000, 0, &piece(0, 2048, 10));
    let root = put(dir.path(), "new.iso", &disc.0);

    let names = ["loop/", "pieces.bin", "short.bin", "안에.txt"];
    let mut found = tree(&p, &root);
    found.sort();
    assert_eq!(found, names);
    assert_eq!(read(&p, &at(&root, "안에.txt")).expect("read"), b"inside");
    let hole = [&bytes[..2048], &[0; 4096], &bytes[2048..]].concat();
    assert_eq!(read(&p, &at(&root, "pieces.bin")).expect("read"), hole);
    assert_eq!(kind(read(&p, &at(&root, "short.bin"))), ErrorKind::Damaged);
    let entry = p.stat(&at(&root, "pieces.bin")).expect("there");
    assert!(entry.attributes.contains(Attributes::HIDDEN));
    let when =
        after_1970(1_709_740_923).and_then(|at| at.checked_add(Duration::from_micros(40_506)));
    assert_eq!(entry.modified, when);
}

#[test]
fn a_udf_that_is_not_read_falls_back_to_the_older_names() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut disc = image("udf.iso");
    // Its anchor stays, and leads to nothing.
    disc[256 * BLOCK + 20..256 * BLOCK + 24].copy_from_slice(&[0; 4]);
    let root = put(dir.path(), "older.iso", &disc);
    let names = tree(&p, &root);
    assert!(names.contains(&"ZEROS.BIN".to_owned()), "{names:?}");
    // Nothing but the newer one, and that is damaged.
    let mut disc = Udf::new();
    disc.0[33 * BLOCK] = 0;
    let root = put(dir.path(), "newer.iso", &disc.0);
    assert_eq!(kind(list(&p, &root)), ErrorKind::Damaged);
}
