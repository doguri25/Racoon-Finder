//! Tars and files that are packed as a whole. Most are made by the `tar` crate; the ones with
//! holes by GNU tar 1.35 (`tar -S`, each in its own way to list the holes).

mod common;

use std::io::{Read, Seek, SeekFrom, Write};
use std::time::{Duration, Instant, SystemTime};

use common::{at, gzip, kind, list, noise, provider, put, read, tree};
use rf_archive::{NameEncoding, Options};
use rf_core::{Attributes, EntryKind, ErrorKind, VPath};
use rf_vfs::{CancelToken, Provider};
use tar::{Builder, EntryType, Header};

fn header(kind: EntryType, size: usize) -> Header {
    let mut header = Header::new_gnu();
    header.set_entry_type(kind);
    header.set_size(size as u64);
    header.set_mode(0o644);
    header.set_mtime(1_700_000_000);
    header
}

fn add(tar: &mut Builder<Vec<u8>>, name: &str, bytes: &[u8]) {
    let mut header = header(EntryType::Regular, bytes.len());
    tar.append_data(&mut header, name, bytes).expect("added");
}

fn link(tar: &mut Builder<Vec<u8>>, kind: EntryType, name: &str, target: &str) {
    let mut header = header(kind, 0);
    tar.append_link(&mut header, name, target).expect("added");
}

/// A tar with a file in a folder, a long name, and a file of some length.
fn sample() -> Vec<u8> {
    let mut tar = Builder::new(Vec::new());
    add(&mut tar, "a/b.txt", b"text of b");
    add(
        &mut tar,
        &format!("a/{}/c", "long".repeat(40)),
        b"text of c",
    );
    add(&mut tar, "noise", &noise(100_000));
    add(&mut tar, "last", b"");
    tar.into_inner().expect("a tar")
}

/// `bytes` packed each way there is, by the extension it has.
fn packed(bytes: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    let mut bz2 = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    bz2.write_all(bytes).expect("packed");
    let options = lzma_rust2::XzOptions::with_preset(1);
    let mut xz = lzma_rust2::XzWriter::new(Vec::new(), options).expect("options");
    xz.write_all(bytes).expect("packed");
    let mut lz4 = lz4_flex::frame::FrameEncoder::new(Vec::new());
    lz4.write_all(bytes).expect("packed");
    let level = ruzstd::encoding::CompressionLevel::Fastest;
    vec![
        ("gz", gzip(bytes)),
        ("bz2", bz2.finish().expect("packed")),
        ("xz", xz.finish().expect("packed")),
        ("lz4", lz4.finish().expect("packed")),
        ("zst", ruzstd::encoding::compress_to_vec(bytes, level)),
    ]
}

#[test]
fn every_packed_tar_lists_and_reads() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let long = "long".repeat(40);
    let mut all = packed(&sample());
    all.push(("tar", sample()));
    for (extension, bytes) in all {
        // The name says nothing of what it is: the bytes do.
        let root = put(dir.path(), &format!("a.{extension}.bin"), &bytes);
        let expected = [
            "a/".to_owned(),
            "a/b.txt".to_owned(),
            format!("a/{long}/"),
            format!("a/{long}/c"),
            "noise".to_owned(),
            "last".to_owned(),
        ];
        assert_eq!(tree(&p, &root), expected, "{extension}");
        assert_eq!(read(&p, &at(&root, "a/b.txt")).expect("read"), b"text of b");
        let c = at(&root, &format!("a/{long}/c"));
        assert_eq!(read(&p, &c).expect("read"), b"text of c");
        assert_eq!(read(&p, &at(&root, "last")).expect("read"), b"");
        let noise_at = at(&root, "noise");
        assert!(read(&p, &noise_at).expect("read") == noise(100_000));
        let mut opened = p.open_read(&noise_at).expect("open");
        for from in [99_990, 5, 50_000] {
            let mut ten = [0; 10];
            opened.seek(SeekFrom::Start(from as u64)).expect("sought");
            opened.read_exact(&mut ten).expect("read");
            assert_eq!(ten, noise(100_000)[from..from + 10], "{extension} {from}");
        }
    }
}

#[test]
fn a_tar_keeps_times_links_and_long_names() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut tar = Builder::new(Vec::new());
    let pax = [
        ("path", "폴더/이름.txt".as_bytes()),
        ("mtime", b"1700000000.25"),
        ("atime", b"-1.5"),
    ];
    tar.append_pax_extensions(pax).expect("added");
    let mut short = header(EntryType::Regular, 4);
    short.set_path("short").expect("a name");
    short.set_mode(0o444);
    short.set_cksum();
    tar.append(&short, &b"text"[..]).expect("added");
    link(&mut tar, EntryType::Symlink, "link", "폴더/이름.txt");
    link(&mut tar, EntryType::Symlink, "out", "../../etc/passwd");
    link(&mut tar, EntryType::Link, "again", "폴더/이름.txt");
    link(&mut tar, EntryType::Link, "of nothing", "gone");
    let bytes = tar.into_inner().expect("a tar");
    for (name, bytes) in [("a.tar", bytes.clone()), ("a.tgz", gzip(&bytes))] {
        let root = put(dir.path(), name, &bytes);
        assert_eq!(
            tree(&p, &root),
            [
                "폴더/",
                "폴더/이름.txt",
                "link",
                "out",
                "again",
                "of nothing"
            ]
        );
        let entry = p.stat(&at(&root, "폴더/이름.txt")).expect("there");
        let at_time = |secs, nanos| SystemTime::UNIX_EPOCH + Duration::new(secs, nanos);
        assert_eq!(entry.modified, Some(at_time(1_700_000_000, 250_000_000)));
        let before = SystemTime::UNIX_EPOCH - Duration::from_millis(1_500);
        assert_eq!(entry.accessed, Some(before));
        assert_eq!(entry.size, 4);
        assert!(entry.attributes.contains(Attributes::READONLY));

        let link = p.stat(&at(&root, "link")).expect("there");
        assert_eq!(link.kind, EntryKind::Symlink);
        assert_eq!(read(&p, &at(&root, "link")).expect("read"), b"text");
        let out = p.read_link(&at(&root, "out")).expect("a link").target;
        assert_eq!(
            out,
            std::path::PathBuf::from(
                "../../etc/passwd".replace('/', std::path::MAIN_SEPARATOR_STR)
            )
        );
        assert_eq!(
            p.stat_target(&at(&root, "out")).expect_err("out").kind(),
            ErrorKind::NotFound
        );
        // Another name of a file is a file with the same bytes.
        let again = p.stat(&at(&root, "again")).expect("there");
        assert_eq!((again.kind, again.size), (EntryKind::File, 4));
        assert_eq!(read(&p, &at(&root, "again")).expect("read"), b"text");
        let nothing = p.stat(&at(&root, "of nothing")).expect("there");
        assert_eq!(nothing.kind, EntryKind::Other);
        assert!(read(&p, &at(&root, "of nothing")).is_err());
    }
}

#[test]
fn a_file_with_holes_reads_whole() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut whole = vec![0; 1 << 20];
    for n in 0..30 {
        let piece = format!("piece {n:02} ").repeat(3);
        let from = n * 32_768 + 16_384;
        whole[from..from + piece.len()].copy_from_slice(piece.as_bytes());
    }
    for (name, packed) in [
        ("gnu", &include_bytes!("data/holes-gnu.tar.gz")[..]),
        ("0.0", include_bytes!("data/holes-pax-0.0.tar.gz")),
        ("0.1", include_bytes!("data/holes-pax-0.1.tar.gz")),
        ("1.0", include_bytes!("data/holes-pax-1.0.tar.gz")),
    ] {
        let mut plain = Vec::new();
        flate2::read::GzDecoder::new(packed)
            .read_to_end(&mut plain)
            .expect("unpacked");
        for (extension, bytes) in [("tar.gz", packed), ("tar", &plain)] {
            let root = put(dir.path(), &format!("{name}.{extension}"), bytes);
            assert_eq!(tree(&p, &root), ["holes.bin", "after.txt"], "{name}");
            let holes = at(&root, "holes.bin");
            assert_eq!(p.stat(&holes).expect("there").size, 1 << 20);
            assert!(read(&p, &holes).expect("read") == whole, "{name}");
            let after = read(&p, &at(&root, "after.txt")).expect("read");
            assert_eq!(after, b"after\n", "{name}");
        }
    }
}

#[test]
fn a_file_that_is_packed_alone_shows_the_file_it_holds() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let text = b"the quick brown fox ".repeat(1_000);
    for (extension, bytes) in packed(&text) {
        let root = put(dir.path(), &format!("a.txt.{extension}"), &bytes);
        let listed = list(&p, &root).expect("listed");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "a.txt");
        assert_eq!(listed[0].size, 20_000);
        assert!(read(&p, &at(&root, "a.txt")).expect("read") == text);
    }
    // Two that were joined are one, and one without a name of its kind keeps its own.
    let joined = [gzip(b"one "), gzip(b"two")].concat();
    let root = put(dir.path(), "joined", &joined);
    assert_eq!(read(&p, &at(&root, "joined")).expect("read"), b"one two");
}

#[test]
fn old_names_read_in_their_encoding() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut tar = Builder::new(Vec::new());
    let (name, ..) = encoding_rs::EUC_KR.encode("보고서 모음/첫째.txt");
    let mut raw = header(EntryType::Regular, 4);
    raw.as_old_mut().name[..name.len()].copy_from_slice(&name);
    raw.set_cksum();
    tar.append(&raw, &b"text"[..]).expect("added");
    let root = put(dir.path(), "a.tar", &tar.into_inner().expect("a tar"));
    assert_eq!(tree(&p, &root), ["보고서 모음/", "보고서 모음/첫째.txt"]);
    let file = root.holder().expect("a file");
    p.set_encoding(&file, NameEncoding::Japanese);
    assert_ne!(tree(&p, &root)[0], "보고서 모음/");
}

/// A target of a link that is as long as the note it is in can be, which may be of one item or, by a
/// trick, of all: a few bytes when it is packed, and as many as it says for each link here.
#[test]
fn a_link_with_an_endless_target_is_refused() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let endless = vec![b'a'; 1 << 20];
    let note = |tar: &mut Builder<Vec<u8>>, kind, bytes: &[u8]| {
        let mut header = header(kind, bytes.len());
        header.set_path("note").expect("a path");
        header.set_cksum();
        tar.append(&header, bytes).expect("added");
    };
    let mut own = Builder::new(Vec::new());
    note(&mut own, EntryType::GNULongLink, &endless);
    link(&mut own, EntryType::Symlink, "link", "x");
    link(&mut own, EntryType::Link, "again", "link");
    let root = put(dir.path(), "own.tar", &own.into_inner().expect("a tar"));
    assert_eq!(kind(list(&p, &root)), ErrorKind::Swells);

    let line = [b" linkpath=".as_slice(), &endless, b"\n"].concat();
    let len = line.len() + 7;
    let line = [len.to_string().into_bytes(), line].concat();
    assert_eq!(line.len(), len);
    let mut all = Builder::new(Vec::new());
    note(&mut all, EntryType::XGlobalHeader, &line);
    link(&mut all, EntryType::Symlink, "link", "x");
    let root = put(dir.path(), "all.tar", &all.into_inner().expect("a tar"));
    let target = p.read_link(&at(&root, "link")).expect("a link").target;
    assert_eq!(target.to_str(), Some("x"));
}

/// Names that are one only here: each of the files is there.
#[test]
fn no_file_goes_missing_when_names_become_one() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    p.set_options(Options {
        compose_names: true,
        ..p.options()
    });
    let mut tar = Builder::new(Vec::new());
    add(&mut tar, "\u{ac00}.txt", b"composed");
    add(&mut tar, "\u{1100}\u{1161}.txt", b"in letters");
    // Again: the last of the ones that have one name in the archive.
    add(&mut tar, "\u{1100}\u{1161}.txt", b"in letters 2");
    add(&mut tar, "./\u{ac00}.txt", b"composed 2");
    let root = put(dir.path(), "a.tar", &tar.into_inner().expect("a tar"));
    assert_eq!(tree(&p, &root), ["\u{ac00}.txt", "\u{ac00}_.txt"]);
    let text = |name: &str| read(&p, &at(&root, name)).expect("read");
    assert_eq!(text("\u{ac00}.txt"), b"composed 2");
    assert_eq!(text("\u{ac00}_.txt"), b"in letters 2");

    // In the wrong encoding, names that differ can look the same.
    let mut tar = Builder::new(Vec::new());
    for name in ["\u{ac00}.txt", "\u{b098}.txt", "\u{b2e4}.txt"] {
        let (name, ..) = encoding_rs::EUC_KR.encode(name);
        let mut header = header(EntryType::Regular, 1);
        header.as_mut_bytes()[..name.len()].copy_from_slice(&name);
        header.set_cksum();
        tar.append(&header, &b"x"[..]).expect("added");
    }
    let root = put(dir.path(), "b.tar", &tar.into_inner().expect("a tar"));
    p.set_encoding(&root.holder().expect("a file"), NameEncoding::Utf8);
    assert_eq!(tree(&p, &root).len(), 3);
}

/// Folders that take the names a file could have, and very many files of that name.
#[test]
fn names_that_are_taken_do_not_take_forever() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut tar = Builder::new(Vec::new());
    let mut folder = |name: &str| {
        let mut header = header(EntryType::Directory, 0);
        tar.append_data(&mut header, name, &b""[..]).expect("added");
    };
    folder("a/");
    folder("a_/");
    for n in 2..3_000 {
        folder(&format!("a_{n}/"));
    }
    for n in 0..3_000 {
        // Each is another name in the archive.
        add(&mut tar, &format!("a{}", "\u{200b}".repeat(n % 20)), b"");
        add(&mut tar, "a", b"");
    }
    let root = put(dir.path(), "a.tar", &tar.into_inner().expect("a tar"));
    let started = Instant::now();
    let listed = list(&p, &root).expect("listed");
    assert!(started.elapsed() < Duration::from_secs(5), "{started:?}");
    assert!(listed.iter().any(|entry| entry.name == "a_3000"));
    let stopped = CancelToken::new();
    stopped.cancel();
    let fresh = provider(dir.path());
    let error = fresh.list(&root, &stopped, &mut |_| {});
    assert_eq!(kind(error), ErrorKind::Cancelled);
}

#[test]
fn what_only_a_mac_has_is_left_out() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut tar = Builder::new(Vec::new());
    for name in ["._a.txt", "a.txt", "._alone", "d/._b", "d/b", "d/.DS_Store"] {
        add(&mut tar, name, b"text");
    }
    let root = put(dir.path(), "a.tar", &tar.into_inner().expect("a tar"));
    assert_eq!(tree(&p, &root), ["a.txt", "._alone", "d/", "d/b"]);
    assert!(p.stat(&at(&root, "._a.txt")).is_err());
    p.set_options(Options {
        hide_mac_files: false,
        ..p.options()
    });
    assert_eq!(tree(&p, &root).len(), 7);
}

#[test]
fn a_tar_with_nothing_in_it_is_empty() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let nothing = [0; 10_240];
    for (name, bytes) in [("a.tar", nothing.to_vec()), ("a.tgz", gzip(&nothing))] {
        let root = put(dir.path(), name, &bytes);
        assert_eq!(tree(&p, &root), [""; 0]);
    }
    // Zeros under another name are only zeros.
    let root = put(dir.path(), "a.bin", &nothing);
    assert_eq!(
        list(&p, &root).expect_err("no archive").kind(),
        ErrorKind::Unsupported
    );
}

/// Whatever the bytes, there is an end, and an error or a list.
#[test]
fn a_bad_tar_is_damaged_and_never_panics() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let gnu = include_bytes!("data/holes-gnu.tar.gz");
    let pax = include_bytes!("data/holes-pax-1.0.tar.gz");
    let mut samples = vec![sample()[..4_096].to_vec()];
    for packed in [&gnu[..], pax] {
        let mut plain = Vec::new();
        flate2::read::GzDecoder::new(packed)
            .read_to_end(&mut plain)
            .expect("unpacked");
        samples.push(plain[..6_144.min(plain.len())].to_vec());
    }
    let try_all = |root: &VPath| {
        for entry in list(&p, root).into_iter().flatten() {
            let path = root.join(entry.name).expect("a name");
            let read = p.open_read(&path).map(|mut opened| {
                let mut some = [0; 4_096];
                (0..16).try_for_each(|_| opened.read(&mut some).map(drop))
            });
            drop(read);
        }
    };
    let path = dir.path().join("bad.tar");
    for (which, bytes) in samples.iter().enumerate() {
        for at in (0..bytes.len()).step_by(3) {
            let mut bad = bytes.clone();
            bad[at] ^= [0x01, 0x80, 0xff][at % 3];
            // The sum is made right again: what it guards is what is tried.
            let block = at / 512 * 512;
            if block + 512 <= bad.len() {
                let sum: u32 = (0..512)
                    .map(|n| match n {
                        148..156 => u32::from(b' '),
                        _ => u32::from(bad[block + n]),
                    })
                    .sum();
                if tar_sum(&bytes[block..block + 512]) {
                    bad[block + 148..block + 156]
                        .copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
                }
            }
            // A name of its own, so that nothing is known of it.
            let path = path.with_extension(format!("{which}-{at}"));
            std::fs::write(&path, &bad).expect("written");
            try_all(&VPath::archive(&VPath::local(&path).expect("a path")));
            std::fs::remove_file(&path).expect("removed");
        }
    }
    let half = gzip(&sample());
    let root = put(dir.path(), "half.tgz", &half[..half.len() / 2]);
    let error = list(&p, &root).expect_err("damaged");
    assert_eq!(error.kind(), ErrorKind::Damaged);
}

/// Whether the sum in the header `block` is one.
fn tar_sum(block: &[u8]) -> bool {
    block[148..154]
        .iter()
        .all(|byte| (b'0'..=b'7').contains(byte))
}
