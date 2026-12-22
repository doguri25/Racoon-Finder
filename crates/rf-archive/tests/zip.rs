//! Zips as folders, made by the `zip` crate and by hand.

mod common;

use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::time::{Duration, Instant, SystemTime};

use common::{at, kind, list, noise, provider, put, read, tree};
use rf_archive::{NameEncoding, Options};
use rf_core::{Attributes, EntryKind, ErrorKind, VPath};
use rf_vfs::{
    CancelToken, Capabilities, Changes, DeleteMode, LocalProvider, MakeMode, Password, Provider,
    RenameMode, WriteMode,
};
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipWriter};

const UNIX: u16 = 3 << 8;

/// One item of a zip made by hand: what it says of itself can be wrong.
#[derive(Clone)]
struct Raw {
    name: Vec<u8>,
    flags: u16,
    method: u16,
    made_by: u16,
    attributes: u32,
    bytes: Vec<u8>,
    size: Option<u32>,
    sum: Option<u32>,
    extra: Vec<u8>,
}

fn raw(name: impl Into<Vec<u8>>, bytes: &[u8]) -> Raw {
    Raw {
        name: name.into(),
        flags: 0,
        method: 0,
        made_by: UNIX,
        attributes: 0,
        bytes: bytes.to_vec(),
        size: None,
        sum: None,
        extra: Vec::new(),
    }
}

/// The zip of `items`. What is in front of each says nothing but its name, as when it was made in
/// one go: only the list knows.
fn zip_of(items: &[Raw]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut listed = Vec::new();
    for item in items {
        let at = u32::try_from(out.len()).expect("small");
        let name = u16::try_from(item.name.len()).expect("a name");
        out.extend(b"PK\x03\x04\x14\0");
        out.extend((item.flags | 8).to_le_bytes());
        out.extend(item.method.to_le_bytes());
        out.extend([0; 16]);
        out.extend(name.to_le_bytes());
        out.extend([0; 2]);
        out.extend(&item.name);
        out.extend(&item.bytes);

        let len = u32::try_from(item.bytes.len()).expect("small");
        listed.extend(b"PK\x01\x02");
        listed.extend((item.made_by | 0x14).to_le_bytes());
        listed.extend(20_u16.to_le_bytes());
        listed.extend((item.flags | 8).to_le_bytes());
        listed.extend(item.method.to_le_bytes());
        // 2024-03-05 13:14:16
        listed.extend(((13_u16 << 11) | (14 << 5) | 8).to_le_bytes());
        listed.extend(((44_u16 << 9) | (3 << 5) | 5).to_le_bytes());
        let sum = item.sum.unwrap_or_else(|| crc32fast::hash(&item.bytes));
        listed.extend(sum.to_le_bytes());
        listed.extend(len.to_le_bytes());
        listed.extend(item.size.unwrap_or(len).to_le_bytes());
        listed.extend(name.to_le_bytes());
        listed.extend(
            u16::try_from(item.extra.len())
                .expect("short")
                .to_le_bytes(),
        );
        listed.extend([0; 6]);
        listed.extend(item.attributes.to_le_bytes());
        listed.extend(at.to_le_bytes());
        listed.extend(&item.name);
        listed.extend(&item.extra);
    }
    let at = u32::try_from(out.len()).expect("small");
    let count = u16::try_from(items.len()).expect("few").to_le_bytes();
    out.extend(&listed);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(count);
    out.extend(count);
    out.extend(u32::try_from(listed.len()).expect("small").to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0; 2]);
    out
}

fn written(add: impl FnOnce(&mut ZipWriter<Cursor<Vec<u8>>>)) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    add(&mut zip);
    zip.finish().expect("made").into_inner()
}

fn korean(name: &str) -> Vec<u8> {
    let (bytes, _, lost) = encoding_rs::EUC_KR.encode(name);
    assert!(!lost, "{name}");
    bytes.into_owned()
}

#[test]
fn the_folders_a_zip_does_not_name_are_there() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let zip = zip_of(&[
        raw("docs/deep/a.txt", b"a"),
        raw("docs/b.txt", b"bb"),
        raw("empty/", b""),
    ]);
    let root = put(dir.path(), "a.zip", &zip);
    assert_eq!(
        tree(&p, &root),
        [
            "docs/",
            "docs/deep/",
            "docs/deep/a.txt",
            "docs/b.txt",
            "empty/"
        ]
    );
    let folder = p.stat(&at(&root, "docs/deep")).expect("there");
    assert_eq!((folder.kind, folder.modified), (EntryKind::Dir, None));
    let file = p.stat(&at(&root, "docs/b.txt")).expect("there");
    assert_eq!((file.kind, file.size), (EntryKind::File, 2));
    assert!(file.modified.is_some());
    // The root has the name of the file.
    let top = p.stat(&root).expect("there");
    assert_eq!(
        (top.name.to_str(), top.kind),
        (Some("a.zip"), EntryKind::Dir)
    );

    assert_eq!(kind(p.stat(&at(&root, "docs/none"))), ErrorKind::NotFound);
    assert_eq!(
        kind(p.stat(&at(&root, "docs/b.txt/x"))),
        ErrorKind::NotFound
    );
    assert_eq!(
        kind(list(&p, &at(&root, "docs/b.txt"))),
        ErrorKind::NotADirectory
    );
    assert_eq!(
        kind(p.open_read(&at(&root, "docs"))),
        ErrorKind::Unsupported
    );
}

#[test]
fn names_that_climb_out_stay_inside() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut windows = raw(r"C:\x\..\y.txt", b"w");
    windows.made_by = 0;
    let zip = zip_of(&[
        raw("../../a", b"up"),
        raw("/etc/passwd", b"root"),
        windows,
        raw(r"one\name", b"back"),
    ]);
    let root = put(dir.path(), "a.zip", &zip);
    let name = if cfg!(windows) {
        "one_name"
    } else {
        r"one\name"
    };
    assert_eq!(
        tree(&p, &root),
        [
            "_/",
            "_/_/",
            "_/_/a",
            "etc/",
            "etc/passwd",
            "x/",
            "x/_/",
            "x/_/y.txt",
            name
        ]
    );
    assert_eq!(read(&p, &at(&root, "etc/passwd")).expect("read"), b"root");
}

#[test]
fn a_korean_zip_without_the_flag_reads_in_korean() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut other = raw(korean("원래이름.txt"), b"2");
    // Its name again, in UTF-8.
    other.extra = [
        &[0x75, 0x70, 5 + 11, 0, 1][..],
        &crc32fast::hash(&other.name).to_le_bytes(),
        "이름이.x".as_bytes(),
    ]
    .concat();
    let zip = zip_of(&[raw(korean("보고서/3월.txt"), b"1"), other]);
    let root = put(dir.path(), "a.zip", &zip);
    let month = "보고서/3월.txt";
    let names = tree(&p, &root);
    assert_eq!(names, ["보고서/", month, "이름이.x"]);
    assert_eq!(read(&p, &at(&root, month)).expect("read"), b"1");

    // Another encoding, and back.
    let file = root.holder().expect("a file");
    p.set_encoding(&file, NameEncoding::Western);
    assert_eq!(p.encoding(&file), NameEncoding::Western);
    assert!(tree(&p, &root)[0].starts_with('║'));
    assert_eq!(kind(p.stat(&at(&root, month))), ErrorKind::NotFound);
    p.set_encoding(&file, NameEncoding::Auto);
    assert_eq!(tree(&p, &root), names);
}

#[test]
fn names_in_utf8_stay_utf8() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut flagged = raw("한글.txt", b"");
    flagged.flags = 1 << 11;
    let root = put(
        dir.path(),
        "a.zip",
        &zip_of(&[raw("보고서.txt", b""), flagged, raw("plain.txt", b"")]),
    );
    assert_eq!(tree(&p, &root), ["보고서.txt", "한글.txt", "plain.txt"]);
}

#[test]
fn the_last_of_two_items_of_one_name_wins() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let zip = zip_of(&[
        raw("a.txt", b"old"),
        raw("b", b"file"),
        raw("a.txt", b"newer"),
        raw("b/c", b""),
    ]);
    let root = put(dir.path(), "a.zip", &zip);
    assert_eq!(tree(&p, &root), ["a.txt", "b_", "b/", "b/c"]);
    assert_eq!(read(&p, &at(&root, "a.txt")).expect("read"), b"newer");
    assert_eq!(read(&p, &at(&root, "b_")).expect("read"), b"file");
}

#[test]
fn mac_files_are_left_out_and_come_back_with_the_option() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let decomposed = "\u{1112}\u{1161}\u{11ab}.txt";
    let zip = zip_of(&[
        raw(decomposed, b""),
        raw("__MACOSX/._x", b""),
        raw(".DS_Store", b""),
    ]);
    let root = put(dir.path(), "a.zip", &zip);
    p.set_options(Options {
        hide_mac_files: true,
        compose_names: true,
    });
    assert_eq!(tree(&p, &root), ["한.txt"]);
    p.set_options(Options {
        hide_mac_files: false,
        compose_names: false,
    });
    assert_eq!(
        tree(&p, &root),
        [decomposed, "__MACOSX/", "__MACOSX/._x", ".DS_Store"]
    );
}

#[test]
fn an_item_reads_and_seeks_however_it_is_packed() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut bytes = b"the quick brown fox ".repeat(5_000);
    bytes.extend(noise(50_000));
    let methods = [
        ("stored", CompressionMethod::Stored),
        ("deflate", CompressionMethod::Deflated),
        ("bzip2", CompressionMethod::Bzip2),
        ("xz", CompressionMethod::Xz),
        ("ppmd", CompressionMethod::Ppmd),
    ];
    let zip = written(|zip| {
        for (name, method) in methods {
            let options = SimpleFileOptions::default().compression_method(method);
            zip.start_file(name, options).expect("started");
            zip.write_all(&bytes).expect("written");
        }
    });
    let root = put(dir.path(), "a.zip", &zip);
    for (name, _) in methods {
        let path = at(&root, name);
        assert!(read(&p, &path).expect("read") == bytes, "{name}");
        let mut file = p.open_read(&path).expect("open");
        for from in [120_000_usize, 7, 149_990, 0] {
            file.seek(SeekFrom::Start(from as u64)).expect("sought");
            let mut ten = [0; 10];
            file.read_exact(&mut ten).expect("read");
            assert_eq!(ten, bytes[from..from + 10], "{name} at {from}");
        }
    }
}

/// An item may say that it needs more memory than there is: it is refused before that is taken.
#[test]
fn an_item_that_asks_for_too_much_memory_is_refused() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut lzma = vec![9, 20, 5, 0, 0x5d];
    lzma.extend(0xf000_0000_u32.to_le_bytes());
    lzma.resize(200, 0);
    let mut xz = Vec::new();
    let options = lzma_rust2::XzOptions::with_preset(1);
    let mut to = lzma_rust2::XzWriter::new(&mut xz, options).expect("options");
    to.write_all(b"some text").expect("packed");
    to.finish().expect("packed");
    // The header of its first block: how long it is, what is in it, the way 0x21 with one byte that
    // says how much memory it takes, and a sum at its end.
    assert_eq!(xz[14..16], [0x21, 1]);
    xz[16] = 39;
    let end = 12 + usize::from(xz[12]) * 4;
    let sum = crc32fast::hash(&xz[12..end]).to_le_bytes();
    xz[end..end + 4].copy_from_slice(&sum);
    for (method, packed) in [(14, &lzma), (95, &xz)] {
        let mut item = raw("x", packed);
        item.method = method;
        item.size = Some(0xf000_0000);
        let root = put(dir.path(), &format!("{method}.zip"), &zip_of(&[item]));
        let refused = kind(read(&p, &at(&root, "x")));
        assert_eq!(refused, ErrorKind::OutOfMemory, "{method}");
    }
}

/// Two ways the crate only reads: LZMA (made by Python's `zipfile`) and Deflate64, which reads
/// what Deflate packs as long as it uses no longest match.
#[test]
fn an_item_packed_in_an_old_way_reads() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let lzma = include_bytes!("data/lzma.zip");
    let root = put(dir.path(), "lzma.zip", lzma);
    let text = read(&p, &at(&root, "lzma.txt")).expect("read");
    assert!(text == b"the quick brown fox ".repeat(200));

    // Its sum is looked at.
    let mut lzma = lzma.to_vec();
    let sum = crc32fast::hash(&text).to_le_bytes();
    let places: Vec<usize> = (0..lzma.len() - 3)
        .filter(|&at| lzma[at..at + 4] == sum)
        .collect();
    for at in places {
        lzma[at] ^= 1;
    }
    let root = put(dir.path(), "changed.zip", &lzma);
    assert_eq!(kind(read(&p, &at(&root, "lzma.txt"))), ErrorKind::Damaged);

    let text = b"0123456789 abcdefghijk 0123456789 lmnopqrst";
    let deflated = written(|zip| {
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file("x", options).expect("started");
        zip.write_all(text).expect("written");
    });
    let packed = zip::ZipArchive::new(Cursor::new(&deflated))
        .expect("a zip")
        .by_index_raw(0)
        .and_then(|mut file| {
            let mut packed = Vec::new();
            file.read_to_end(&mut packed)?;
            Ok(packed)
        })
        .expect("packed");
    let mut item = raw("x", &packed);
    item.method = 9;
    item.size = Some(43);
    item.sum = Some(crc32fast::hash(text));
    let root = put(dir.path(), "deflate64.zip", &zip_of(&[item]));
    assert_eq!(read(&p, &at(&root, "x")).expect("read"), text);
}

#[test]
fn an_item_that_is_not_what_the_list_says_fails() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut longer = raw("longer", b"0123456789");
    longer.size = Some(4);
    let mut shorter = raw("shorter", b"0123456789");
    shorter.size = Some(40);
    let mut sum = raw("sum", b"0123456789");
    sum.sum = Some(1);
    let mut unknown = raw("unknown", b"0123456789");
    unknown.method = 77;
    let mut pipe = raw("pipe", b"");
    pipe.attributes = 0o010_644 << 16;
    let zip = zip_of(&[longer, shorter, sum, unknown, pipe, raw("good", b"good")]);
    let root = put(dir.path(), "a.zip", &zip);
    let read = |name| read(&p, &at(&root, name));
    // The size is 4, and more follows: the crate or the stream says so.
    assert!(matches!(
        kind(read("longer")),
        ErrorKind::Swells | ErrorKind::Damaged
    ));
    assert_eq!(kind(read("shorter")), ErrorKind::Damaged);
    assert_eq!(kind(read("sum")), ErrorKind::Damaged);
    assert_eq!(kind(read("unknown")), ErrorKind::Unsupported);
    assert_eq!(kind(read("pipe")), ErrorKind::Unsupported);
    assert_eq!(read("good").expect("read"), b"good");
}

#[test]
fn an_archive_that_changed_is_read_again() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let root = put(dir.path(), "a.zip", &zip_of(&[raw("one", b"1")]));
    assert_eq!(tree(&p, &root), ["one"]);
    let mut held = p.open_read(&at(&root, "one")).expect("open");
    put(
        dir.path(),
        "a.zip",
        &zip_of(&[raw("two", b"22"), raw("three", b"")]),
    );
    // What was opened before reads on from the file it opened; an item opened now never gives the
    // bytes of another one.
    let mut byte = [0; 1];
    held.read_exact(&mut byte).expect("read");
    match p.open_read(&at(&root, "one")) {
        Ok(mut file) => assert!(file.read(&mut byte).is_err()),
        Err(error) => assert!(
            matches!(
                error.kind(),
                ErrorKind::ArchiveChanged | ErrorKind::NotFound
            ),
            "{error}"
        ),
    }
    assert_eq!(tree(&p, &root), ["two", "three"]);
    assert_eq!(read(&p, &at(&root, "two")).expect("read"), b"22");

    std::fs::remove_file(dir.path().join("a.zip")).expect("nothing holds it");
    assert_eq!(kind(list(&p, &root)), ErrorKind::NotFound);
}

#[test]
fn a_locked_item_asks_for_the_password_and_says_when_it_is_wrong() {
    let dir = tempfile::tempdir().expect("a folder");
    let bytes = noise(3_000);
    let aes = written(|zip| {
        let options = SimpleFileOptions::default().with_aes_encryption(AesMode::Aes256, "가나다");
        zip.start_file("docs/locked", options).expect("started");
        zip.write_all(&bytes).expect("written");
        zip.start_file("open", SimpleFileOptions::default())
            .expect("started");
        zip.write_all(b"open").expect("written");
    });
    let old = old_locked("docs/locked", &bytes, &korean("가나다"));
    for (name, zip, open) in [("aes.zip", aes, true), ("old.zip", old, false)] {
        let p = provider(dir.path());
        let root = put(dir.path(), name, &zip);
        let locked = at(&root, "docs/locked");
        let entry = p.stat(&locked).expect("there");
        assert_eq!((entry.kind, entry.size), (EntryKind::File, 3_000), "{name}");
        assert!(entry.attributes.contains(Attributes::ENCRYPTED));
        assert_eq!(
            kind(p.open_read(&locked)),
            ErrorKind::PasswordNeeded,
            "{name}"
        );
        for wrong in ["", "x", "가나"] {
            let wrong = Password::new(wrong);
            assert_eq!(
                kind(p.unlock(&locked, &wrong)),
                ErrorKind::PasswordWrong,
                "{name}"
            );
            assert_eq!(
                kind(p.unlock(&root, &wrong)),
                ErrorKind::PasswordWrong,
                "{name}"
            );
        }
        assert_eq!(
            kind(p.open_read(&locked)),
            ErrorKind::PasswordNeeded,
            "{name}"
        );
        // For the folder it is in: the password is the archive's.
        p.unlock(&at(&root, "docs"), &Password::new("가나다"))
            .expect("right");
        assert!(read(&p, &locked).expect("read") == bytes, "{name}");
        if open {
            assert_eq!(read(&p, &at(&root, "open")).expect("read"), b"open");
            p.unlock(&at(&root, "open"), &Password::new("any"))
                .expect("nothing is locked");
        }
        let shown = format!("{p:?} {:?}", Password::new("가나다"));
        assert!(!shown.contains("가나다"), "{shown}");
    }
}

/// A zip with one item, locked the old way (`ZipCrypto`) with the bytes `password`.
fn old_locked(name: &str, bytes: &[u8], password: &[u8]) -> Vec<u8> {
    zip_of(&[locked(raw(name, bytes), password)])
}

/// `item` with its bytes locked.
fn locked(item: Raw, password: &[u8]) -> Raw {
    locked_behind(item, password, &noise(12))
}

/// `item` with its bytes locked, behind the ones of `head`.
fn locked_behind(mut item: Raw, password: &[u8], head: &[u8]) -> Raw {
    struct Keys(u32, u32, u32);
    impl Keys {
        fn step(sum: u32, byte: u8) -> u32 {
            let mut sum = sum ^ u32::from(byte);
            for _ in 0..8 {
                sum = if sum & 1 == 1 {
                    sum >> 1 ^ 0xedb8_8320
                } else {
                    sum >> 1
                };
            }
            sum
        }
        fn feed(&mut self, byte: u8) {
            self.0 = Self::step(self.0, byte);
            self.1 = (self.1.wrapping_add(self.0 & 0xff))
                .wrapping_mul(134_775_813)
                .wrapping_add(1);
            self.2 = Self::step(self.2, self.1.to_le_bytes()[3]);
        }
        fn lock(&mut self, byte: u8) -> u8 {
            let key = (self.2 & 0xffff) | 2;
            let locked = byte ^ (key.wrapping_mul(key ^ 1) >> 8).to_le_bytes()[0];
            self.feed(byte);
            locked
        }
    }
    let mut keys = Keys(0x1234_5678, 0x2345_6789, 0x3456_7890);
    for &byte in password {
        keys.feed(byte);
    }
    // The last byte in front is the high one of the item's time, as its sizes follow it.
    let mut head = head.to_vec();
    head[11] = ((13_u16 << 11) | (14 << 5) | 8).to_le_bytes()[1];
    let len = u32::try_from(item.bytes.len()).expect("small");
    item.flags = 1;
    item.size = item.size.or(Some(len));
    item.sum = item.sum.or(Some(crc32fast::hash(&item.bytes)));
    item.bytes = head
        .iter()
        .chain(&item.bytes)
        .map(|&byte| keys.lock(byte))
        .collect();
    item
}

#[test]
fn an_item_in_zstandard_reads_locked_or_not() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let text = b"the quick brown fox ".repeat(5_000);
    let zstd = |name: &str| {
        let level = ruzstd::encoding::CompressionLevel::Fastest;
        let mut item = raw(name, &ruzstd::encoding::compress_to_vec(&text[..], level));
        item.method = 93;
        item.size = Some(100_000);
        item.sum = Some(crc32fast::hash(&text));
        item
    };
    let mut wrong = zstd("wrong");
    wrong.sum = Some(1);
    let zip = zip_of(&[zstd("open"), locked(zstd("locked"), b"pass"), wrong]);
    let root = put(dir.path(), "a.zip", &zip);
    assert!(read(&p, &at(&root, "open")).expect("read") == text);
    assert_eq!(kind(read(&p, &at(&root, "wrong"))), ErrorKind::Damaged);
    let locked = at(&root, "locked");
    assert_eq!(kind(read(&p, &locked)), ErrorKind::PasswordNeeded);
    assert_eq!(
        kind(p.unlock(&locked, &Password::new("word"))),
        ErrorKind::PasswordWrong
    );
    p.unlock(&locked, &Password::new("pass")).expect("right");
    assert!(read(&p, &locked).expect("read") == text);
}

/// A password can pass the check in front of an item locked the old way and still be wrong: of
/// 256 wrong ones one does, and then the bytes tell.
#[test]
fn a_password_that_only_seems_right_is_wrong() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let zip = old_locked("a", &noise(500), b"right");
    let root = put(dir.path(), "a.zip", &zip);
    for wrong in 0..1_000 {
        let wrong = Password::new(wrong.to_string());
        assert_eq!(kind(p.unlock(&root, &wrong)), ErrorKind::PasswordWrong);
    }
}

/// Only a part of a large item is read to see whether a password is right, and all of it before
/// something is locked with that.
#[test]
fn nothing_is_locked_with_a_password_that_only_seems_right() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let zip = old_locked("a", &noise((16 << 20) + 5_000), b"right");
    let root = put(dir.path(), "a.zip", &zip);
    let seems = (0..5_000)
        .map(|word| Password::new(word.to_string()))
        .find(|word| p.unlock(&root, word).is_ok())
        .expect("one of 256 does");
    let adds = Changes {
        adds: true,
        ..Changes::default()
    };
    let repack = |adds: &Changes| {
        let new = VPath::local(dir.path().join("new")).expect("a path");
        let into = LocalProvider::new().open_make(&new, MakeMode::New);
        let cancel = CancelToken::new();
        let made = p.repack(&root, into.expect("made"), adds, &cancel, &mut |_| {});
        std::fs::remove_file(dir.path().join("new")).expect("removed");
        made.map(drop)
    };
    assert_eq!(kind(repack(&adds)), ErrorKind::PasswordWrong);
    repack(&Changes::default()).expect("nothing is locked");
    p.unlock(&root, &Password::new("right")).expect("right");
    repack(&adds).expect("one of the two is right");
    drop(seems);
}

/// With a right password, and one that was right for another archive: of 256 items one seems to
/// open with the wrong one as well.
#[test]
fn each_of_many_locked_items_opens_with_the_password_it_has() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let text = |n: usize| format!("text {n}").repeat(20).into_bytes();
    let heads = noise(12 * 1_000);
    let mut items: Vec<Raw> = (0..1_000)
        .map(|n| {
            let item = raw(format!("f{n}"), &text(n));
            // It is one password, in two ways to write it.
            let password = korean("\u{ac00}\u{b098}\u{b2e4}");
            locked_behind(item, &password, &heads[12 * n..][..12])
        })
        .collect();
    let mut damaged = locked(
        raw("damaged", &noise(500)),
        &korean("\u{ac00}\u{b098}\u{b2e4}"),
    );
    damaged.bytes[40] ^= 1;
    items.push(damaged);
    let root = put(dir.path(), "a.zip", &zip_of(&items));
    let password = Password::new("\u{ac00}\u{b098}\u{b2e4}");
    p.unlock(&root, &password).expect("right");
    for n in 0..1_000 {
        let there = read(&p, &at(&root, &format!("f{n}"))).expect("read");
        assert_eq!(there, text(n), "{n}");
    }
    // The password was right for others: it is the item that is wrong, and asking again is no use.
    let damaged = at(&root, "damaged");
    assert_eq!(kind(read(&p, &damaged)), ErrorKind::Damaged);
    assert_eq!(kind(p.unlock(&damaged, &password)), ErrorKind::Damaged);
}

/// Numbers that lead past the end of all numbers.
#[test]
fn a_list_at_the_end_of_all_numbers_is_damaged() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut zip = zip_of(&[raw("a", b"a")]);
    let mut end = zip.split_off(zip.len() - 22);
    let large_at = zip.len() as u64;
    zip.extend(b"PK\x06\x06");
    zip.extend(44_u64.to_le_bytes());
    zip.extend([45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    for number in [1, 1, 47, u64::MAX - 10] {
        zip.extend(number.to_le_bytes());
    }
    zip.extend(b"PK\x06\x07\0\0\0\0");
    zip.extend(large_at.to_le_bytes());
    zip.extend(1_u32.to_le_bytes());
    end[16..20].fill(0xff);
    zip.extend(end);
    let root = put(dir.path(), "a.zip", &zip);
    assert_eq!(kind(list(&p, &root)), ErrorKind::Damaged);
}

/// A program that only writes the short numbers says 0 of 65,536 items.
#[test]
fn a_list_is_not_empty_because_its_count_is_0() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut zip = zip_of(&[raw("a", b"a")]);
    let end = zip.len() - 22;
    zip[end + 8..end + 12].fill(0);
    let root = put(dir.path(), "a.zip", &zip);
    assert_eq!(tree(&p, &root), ["a"]);
}

/// Each of many small archives is read once, however often a job comes to it. Without a look at its
/// file for a moment, one that was read has its list, and one that was not has nothing to read.
#[test]
fn many_small_archives_stay_open() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let roots: Vec<_> = (0..40)
        .map(|n| put(dir.path(), &format!("{n}.zip"), &zip_of(&[raw("a", b"a")])))
        .collect();
    let started = Instant::now();
    for root in &roots {
        p.stat(&at(root, "a")).expect("there");
    }
    for n in 0..roots.len() {
        std::fs::remove_file(dir.path().join(format!("{n}.zip"))).expect("removed");
    }
    let there = roots.iter().filter(|root| p.stat(&at(root, "a")).is_ok());
    let there = there.count();
    // On a machine that is this slow it had to look.
    if started.elapsed() < Duration::from_secs(1) {
        assert_eq!(there, roots.len());
    }
}

#[test]
fn an_archive_in_an_archive_opens() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let innermost = zip_of(&[raw("안/깊은 곳.txt", b"deep")]);
    let inner = zip_of(&[raw("innermost.zip", &innermost)]);
    let root = put(dir.path(), "a.zip", &zip_of(&[raw("in/inner.zip", &inner)]));
    let inner = VPath::archive(&at(&root, "in/inner.zip"));
    let innermost = VPath::archive(&at(&inner, "innermost.zip"));
    assert_eq!(tree(&p, &innermost), ["안/", "안/깊은 곳.txt"]);
    let deep = at(&innermost, "안/깊은 곳.txt");
    assert_eq!(read(&p, &deep).expect("read"), b"deep");
    assert_eq!(VPath::parse(&deep.to_uri()).expect("an address"), deep);
    let text = VPath::archive(&deep);
    assert_eq!(kind(list(&p, &text)), ErrorKind::Unsupported, "no archive");
    let folder = VPath::archive(&at(&root, "in"));
    assert_eq!(kind(list(&p, &folder)), ErrorKind::Unsupported);

    // One in the other with no end.
    let mut endless = root;
    for _ in 0..40 {
        endless = VPath::archive(&at(&endless, "in/inner.zip"));
    }
    assert_eq!(kind(list(&p, &endless)), ErrorKind::Unsupported);
}

#[test]
fn links_lead_to_what_is_in_the_archive() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let link = |name: &str, target: &str| {
        let mut link = raw(name, target.as_bytes());
        link.attributes = 0o120_777 << 16;
        link
    };
    let zip = zip_of(&[
        raw("docs/a.txt", b"text"),
        link("bin/a", "../docs/a.txt"),
        link("docs-link", "docs"),
        link("through", "docs-link/a.txt"),
        link("out", "../../etc/passwd"),
        link("root", "/etc/passwd"),
        link("round", "round"),
    ]);
    let root = put(dir.path(), "a.zip", &zip);
    let link = |name| p.read_link(&at(&root, name));
    let target = |parts: &[&str]| parts.iter().collect::<std::path::PathBuf>();
    let a = link("bin/a").expect("a link");
    assert_eq!(
        (a.target, a.is_dir),
        (target(&["..", "docs", "a.txt"]), false)
    );
    let docs = link("docs-link").expect("a link");
    assert_eq!((docs.target, docs.is_dir), (target(&["docs"]), true));
    assert!(!link("out").expect("a link").is_dir);
    assert!(kind(link("docs")) != ErrorKind::NotFound, "no link");

    assert_eq!(
        p.stat(&at(&root, "bin/a")).expect("there").kind,
        EntryKind::Symlink
    );
    let through = p.stat_target(&at(&root, "through")).expect("there");
    assert_eq!((through.name.to_str(), through.size), (Some("through"), 4));
    assert_eq!(read(&p, &at(&root, "bin/a")).expect("read"), b"text");
    assert_eq!(read(&p, &at(&root, "through")).expect("read"), b"text");
    for out in ["out", "root", "round"] {
        assert_eq!(
            kind(p.stat_target(&at(&root, out))),
            ErrorKind::NotFound,
            "{out}"
        );
        assert_eq!(
            kind(p.open_read(&at(&root, out))),
            ErrorKind::NotFound,
            "{out}"
        );
    }
}

#[test]
fn times_and_attributes_come_along() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    let mut unix = raw("unix", b"");
    unix.attributes = 0o100_444 << 16;
    unix.extra = [&[0x55, 0x54, 5, 0, 1][..], &1_600_000_000_u32.to_le_bytes()].concat();
    let mut windows = raw("windows", b"");
    windows.made_by = 0;
    windows.attributes = 0x03;
    let ticks = (1_600_000_000_u64 + 11_644_473_600) * 10_000_000;
    windows.extra = [
        &[0x0a, 0, 32, 0, 0, 0, 0, 0, 1, 0, 24, 0][..],
        &(ticks + 5).to_le_bytes(),
        &ticks.to_le_bytes(),
        &(ticks - 10_000_000).to_le_bytes(),
    ]
    .concat();
    let mut folder = raw("folder", b"");
    folder.made_by = 0;
    folder.attributes = 0x10;
    let root = put(dir.path(), "a.zip", &zip_of(&[unix, windows, folder]));
    let unix = p.stat(&at(&root, "unix")).expect("there");
    assert_eq!(unix.modified, Some(when));
    assert!(unix.attributes.contains(Attributes::READONLY));
    let windows = p.stat(&at(&root, "windows")).expect("there");
    assert_eq!(windows.modified, Some(when + Duration::from_nanos(500)));
    assert_eq!(windows.accessed, Some(when));
    assert_eq!(windows.created, Some(when - Duration::from_secs(1)));
    assert_eq!(
        windows.attributes,
        Attributes::READONLY | Attributes::HIDDEN
    );
    assert_eq!(
        p.stat(&at(&root, "folder")).expect("there").kind,
        EntryKind::Dir
    );
}

#[test]
fn a_zip_behind_a_program_or_with_a_comment_opens() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let zip = zip_of(&[raw("a.txt", b"text"), raw("b.txt", b"more")]);
    let mut program = b"MZ this program unpacks itself".repeat(10_000);
    program.extend(&zip);
    // What tells that it is one is at its end, so a program is asked for as an archive.
    let mut comment = zip.clone();
    let len = comment.len();
    // A comment that looks like the end of another zip.
    let text = [b"PK\x05\x06".as_slice(), &[0; 30]].concat();
    comment[len - 2..].copy_from_slice(&34_u16.to_le_bytes());
    comment.extend(text);
    // Something after the end, as an unfinished download over a larger file leaves.
    let trailing = [&zip[..], &[0; 100]].concat();
    for (name, bytes) in [("a.exe", program), ("c.zip", comment), ("t.zip", trailing)] {
        let root = put(dir.path(), name, &bytes);
        assert_eq!(tree(&p, &root), ["a.txt", "b.txt"], "{name}");
        assert_eq!(
            read(&p, &at(&root, "b.txt")).expect("read"),
            b"more",
            "{name}"
        );
    }
    let empty = put(dir.path(), "empty.zip", &zip_of(&[]));
    assert_eq!(tree(&p, &empty), [""; 0]);
}

#[test]
fn a_zip_with_large_numbers_opens() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let zip = written(|zip| {
        for name in 0..70_000 {
            let options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .large_file(name == 69_999);
            zip.start_file(format!("{}/{name}", name % 7), options)
                .expect("started");
            zip.write_all(name.to_string().as_bytes()).expect("written");
        }
    });
    let root = put(dir.path(), "a.zip", &zip);
    assert_eq!(list(&p, &root).expect("listed").len(), 7);
    assert_eq!(list(&p, &at(&root, "3")).expect("listed").len(), 10_000);
    assert_eq!(read(&p, &at(&root, "6/69999")).expect("read"), b"69999");
}

/// Only as a whole is it changed: no single call writes it anew.
#[test]
fn no_call_changes_an_item() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let root = put(dir.path(), "a.zip", &zip_of(&[raw("a", b"1")]));
    let (a, b) = (at(&root, "a"), at(&root, "b"));
    assert_eq!(p.capabilities(&root), Capabilities::WRITE);
    assert_eq!(kind(p.create_dir(&b)), ErrorKind::ReadOnly);
    assert_eq!(kind(p.create_file(&b)), ErrorKind::ReadOnly);
    assert_eq!(
        kind(p.rename(&a, &b, RenameMode::NoReplace)),
        ErrorKind::ReadOnly
    );
    assert_eq!(
        kind(p.delete(&a, DeleteMode::Permanent)),
        ErrorKind::ReadOnly
    );
    assert_eq!(
        kind(p.delete(&a, DeleteMode::Trash)),
        ErrorKind::Unsupported
    );
    assert_eq!(
        kind(p.open_write(&b, WriteMode::CreateNew)),
        ErrorKind::ReadOnly
    );
    assert_eq!(p.space(&root).expect("no volume"), None);
}

#[test]
fn a_cancelled_listing_stops_and_the_next_one_lists() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let root = put(dir.path(), "a.zip", &zip_of(&[raw("a", b"1")]));
    let cancel = CancelToken::new();
    cancel.cancel();
    let mut sink = |_| panic!("nothing is listed");
    assert_eq!(
        kind(p.list(&root, &cancel, &mut sink)),
        ErrorKind::Cancelled
    );
    assert_eq!(tree(&p, &root), ["a"]);
    // Many at once read it once and see the same.
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| assert_eq!(tree(&p, &root), ["a"]));
        }
    });
}

/// Whatever a zip says, it is listed and read or refused: nothing panics, and nothing goes on
/// without an end.
#[test]
fn a_bad_zip_is_refused_and_never_panics() {
    let dir = tempfile::tempdir().expect("a folder");
    let good = written(|zip| {
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file("docs/a.txt", deflated).expect("started");
        zip.write_all(&b"text ".repeat(50)).expect("written");
        zip.start_file(
            "b",
            deflated
                .with_aes_encryption(AesMode::Aes128, "p")
                .large_file(true),
        )
        .expect("started");
        zip.write_all(b"locked").expect("written");
        zip.add_symlink("l", "docs/a.txt", SimpleFileOptions::default())
            .expect("added");
    });
    // To try a password takes a thousand times what the rest does.
    let try_out = |bytes: &[u8], unlock: bool| {
        let p = provider(dir.path());
        let root = put(dir.path(), "bad.zip", bytes);
        let Ok(entries) = list(&p, &root) else {
            return false;
        };
        if unlock {
            let _ = p.unlock(&root, &Password::new("p"));
        }
        for entry in entries {
            let path = root.join(&entry.name).expect("a name that can be");
            let _ = p.stat_target(&path);
            let _ = read(&p, &path);
            let _ = list(&p, &path);
        }
        let _ = read(&p, &at(&root, "docs/a.txt"));
        true
    };
    assert!(try_out(&good, true));
    for len in (0..good.len()).step_by(3) {
        try_out(&good[..len], false);
    }
    let mut bad = good.clone();
    for (at, &byte) in good.iter().enumerate() {
        for (nth, other) in [0, 0xff, byte ^ 1, byte ^ 0x80].into_iter().enumerate() {
            bad[at] = other;
            try_out(&bad, nth == at % 16);
        }
        bad[at] = byte;
    }
}
