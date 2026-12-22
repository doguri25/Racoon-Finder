//! Zips that are changed: what stays is as it was, what is added reads beside it.

mod common;
mod make;

use std::io::{Cursor, Write};
use std::path::Path;

use common::{at, kind, noise, provider, put, read, tree};
use make::{dir, end, file, path};
use rf_archive::{ArchiveProvider, NameEncoding, Options};
use rf_core::{Attributes, ErrorKind, Result, VPath};
use rf_vfs::{
    CancelToken, Changes, LocalProvider, MakeMode, PackError, Packing, Password, Provider,
};
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipWriter};

/// One item of a zip made by hand.
#[derive(Clone, Default)]
struct Raw {
    name: Vec<u8>,
    flags: u16,
    bytes: Vec<u8>,
    /// Extra fields, in front of the item and in the list.
    local: Vec<u8>,
    listed: Vec<u8>,
    comment: Vec<u8>,
    /// What follows the bytes.
    behind: Vec<u8>,
}

fn raw(name: impl Into<Vec<u8>>, bytes: &[u8]) -> Raw {
    Raw {
        name: name.into(),
        bytes: bytes.to_vec(),
        ..Raw::default()
    }
}

/// `items` as they are in a zip, one after the other, and their records in its list, each with
/// where it says the item is.
fn parts_of(items: &[Raw], from: usize) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let short = |len: usize| u16::try_from(len).expect("short").to_le_bytes();
    let long = |len: usize| u32::try_from(len).expect("small").to_le_bytes();
    let mut place = from;
    let (mut bodies, mut records) = (Vec::new(), Vec::new());
    for item in items {
        let mut same = item.flags.to_le_bytes().to_vec();
        // Stored, on 2024-03-05 at 13:14:16.
        same.extend([0, 0, 0xc8, 0x69, 0x65, 0x58]);
        same.extend(crc32fast::hash(&item.bytes).to_le_bytes());
        same.extend([long(item.bytes.len()), long(item.bytes.len())].concat());
        same.extend(short(item.name.len()));

        let mut body = b"PK\x03\x04\x14\0".to_vec();
        body.extend(&same);
        body.extend(short(item.local.len()));
        for part in [&item.name, &item.local, &item.bytes, &item.behind] {
            body.extend(part);
        }

        let mut record = b"PK\x01\x02\x14\x03\x14\0".to_vec();
        record.extend(&same);
        record.extend(short(item.listed.len()));
        record.extend(short(item.comment.len()));
        record.extend([0; 8]);
        record.extend(long(place));
        for part in [&item.name, &item.listed, &item.comment] {
            record.extend(part);
        }
        place += body.len();
        bodies.push(body);
        records.push(record);
    }
    (bodies, records)
}

/// The zip of `items` behind `front`, with `comment`.
fn zip_of(front: &[u8], items: &[Raw], comment: &[u8]) -> Vec<u8> {
    let (bodies, records) = parts_of(items, front.len());
    let mut out = front.to_vec();
    out.extend(bodies.concat());
    let list = records.concat();
    let count = u16::try_from(items.len()).expect("few").to_le_bytes();
    let at = u32::try_from(out.len()).expect("small").to_le_bytes();
    let len = u32::try_from(list.len()).expect("small").to_le_bytes();
    out.extend(list);
    out.extend([&b"PK\x05\x06\0\0\0\0"[..], &count, &count, &len, &at].concat());
    out.extend(u16::try_from(comment.len()).expect("short").to_le_bytes());
    out.extend(comment);
    out
}

fn korean(name: &str) -> Vec<u8> {
    let (bytes, _, lost) = encoding_rs::EUC_KR.encode(name);
    assert!(!lost, "{name}");
    bytes.into_owned()
}

fn gone(root: &VPath, names: &[&str]) -> Changes {
    Changes {
        gone: names.iter().map(|name| at(root, name)).collect(),
        ..Changes::default()
    }
}

fn renamed(root: &VPath, names: &[(&str, &str)]) -> Changes {
    let renamed = names
        .iter()
        .map(|(from, to)| (at(root, from), at(root, to)));
    Changes {
        renamed: renamed.collect(),
        ..Changes::default()
    }
}

fn adding() -> Changes {
    Changes {
        adds: true,
        ..Changes::default()
    }
}

/// Starts the change of the archive with the root `root`, in the file `new` of `dir`.
fn begin(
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
    let size = p.packed_size(root).expect("known");
    assert!(moved <= size, "{moved} of {size}");
    packing
}

/// Changes the archive with the root `root` and nothing more, and gives the bytes of the new one,
/// which goes in its place.
fn change(p: &ArchiveProvider, dir: &Path, root: &VPath, changes: &Changes) -> Vec<u8> {
    end(begin(p, dir, root, changes).expect("begun"));
    replace(p, dir, root)
}

fn replace(p: &ArchiveProvider, dir: &Path, root: &VPath) -> Vec<u8> {
    let file = root.holder().expect("a file");
    std::fs::rename(dir.join("new"), file.as_local().expect("of a disk")).expect("in place");
    p.repacked(root);
    std::fs::read(file.as_local().expect("of a disk")).expect("there")
}

#[test]
fn what_stays_is_the_same_bytes() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let items = [
        raw("a.txt", b"first"),
        raw("d/", b""),
        raw("d/b.txt", b"second"),
        raw("c.txt", b"third"),
    ];
    let root = put(work.path(), "a.zip", &zip_of(b"", &items, b""));
    // The one in the middle goes: as if it had never been put in.
    let left = [items[0].clone(), items[1].clone(), items[3].clone()];
    let now = change(&p, work.path(), &root, &gone(&root, &["d/b.txt"]));
    assert!(now == zip_of(b"", &left, b""));
    assert_eq!(tree(&p, &root), ["a.txt", "d/", "c.txt"]);
    assert_eq!(read(&p, &at(&root, "c.txt")).expect("read"), b"third");

    let now = change(&p, work.path(), &root, &Changes::default());
    assert!(now == zip_of(b"", &left, b""));
}

/// In what order the items are in the file is not the list's to say.
#[test]
fn items_in_another_order_than_the_list_stay_so() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let items = ["a", "b", "c"].map(|name| raw(name, name.repeat(50).as_bytes()));
    let mut zip = zip_of(b"", &items, b"");
    let (bodies, records) = parts_of(&items, 0);
    let at_list = bodies.concat().len();
    let turned = [&records[2][..], &records[0], &records[1]].concat();
    zip[at_list..at_list + turned.len()].copy_from_slice(&turned);
    let root = put(work.path(), "a.zip", &zip);
    assert_eq!(tree(&p, &root), ["c", "a", "b"]);
    let now = change(&p, work.path(), &root, &gone(&root, &["a"]));
    assert!(now.starts_with(&bodies[1..].concat()));
    assert_eq!(tree(&p, &root), ["c", "b"]);
    for name in ["b", "c"] {
        let there = read(&p, &at(&root, name)).expect("read");
        assert_eq!(there, name.repeat(50).as_bytes());
    }
}

#[test]
fn a_korean_name_stays_as_it_was_written() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let items = [
        raw(korean("문서/한글.txt"), b"1"),
        raw(korean("문서/그림.txt"), b"2"),
        raw(korean("보고서.txt"), b"3"),
    ];
    let root = put(work.path(), "a.zip", &zip_of(b"", &items, b""));
    let now = change(&p, work.path(), &root, &gone(&root, &["문서/그림.txt"]));
    assert!(now == zip_of(b"", &[items[0].clone(), items[2].clone()], b""));

    // One that gets another name gets it in UTF-8; the one beside it keeps its own.
    let to = renamed(&root, &[("보고서.txt", "새 보고서.txt")]);
    let now = change(&p, work.path(), &root, &to);
    let new = Raw {
        flags: 1 << 11,
        ..raw("새 보고서.txt", b"3")
    };
    assert!(now == zip_of(b"", &[items[0].clone(), new], b""));
    assert_eq!(tree(&p, &root), ["문서/", "문서/한글.txt", "새 보고서.txt"]);
}

/// A name of a folder is a part of the names of what is in it: those are in one encoding whole.
#[test]
fn a_renamed_folder_takes_what_is_below_it() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let items = [
        raw(korean("문서/"), b""),
        raw(korean("문서/안/한글.txt"), b"1"),
        raw("문서 아님.txt".as_bytes(), b"2"),
        raw(korean("다른 곳/x"), b"3"),
    ];
    let mut items = items.to_vec();
    items[2].flags = 1 << 11;
    let root = put(work.path(), "a.zip", &zip_of(b"", &items, b""));
    let to = renamed(&root, &[("문서", "다른 곳/papers")]);
    change(&p, work.path(), &root, &to);
    assert_eq!(
        tree(&p, &root),
        [
            "다른 곳/",
            "다른 곳/papers/",
            "다른 곳/papers/안/",
            "다른 곳/papers/안/한글.txt",
            "다른 곳/x",
            "문서 아님.txt",
        ]
    );
    let item = at(&root, "다른 곳/papers/안/한글.txt");
    assert_eq!(read(&p, &item).expect("read"), b"1");
}

/// Two items change places, and one goes out of a folder that moves.
#[test]
fn changes_are_all_of_what_was_there() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let items = ["a", "b", "d/x", "d/y", "d/z"].map(|name| raw(name, name.as_bytes()));
    let root = put(work.path(), "a.zip", &zip_of(b"", &items, b""));
    let changes = Changes {
        gone: vec![at(&root, "d/y")],
        ..renamed(&root, &[("a", "b"), ("b", "a"), ("d", "e"), ("d/x", "x")])
    };
    change(&p, work.path(), &root, &changes);
    assert_eq!(tree(&p, &root), ["b", "a", "x", "e/", "e/z"]);
    for (name, bytes) in [("b", "a"), ("a", "b"), ("x", "d/x"), ("e/z", "d/z")] {
        let there = read(&p, &at(&root, name)).expect("read");
        assert_eq!(there, bytes.as_bytes(), "{name}");
    }
}

#[test]
fn a_field_nobody_knows_stays() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let field = b"\xfe\xca\x03\0abc";
    // A name in UTF-8 next to the one in some other encoding, with the sum of that one.
    let name = korean("한글");
    let mut unicode = b"\x75\x70\x0b\0\x01".to_vec();
    unicode.extend(crc32fast::hash(&name).to_le_bytes());
    unicode.extend("한글".as_bytes());
    let with = |fields: &[&[u8]]| Raw {
        local: fields.concat(),
        listed: [fields.concat(), b"\0".to_vec()].concat(),
        comment: korean("설명"),
        ..raw(name.clone(), b"1")
    };
    let item = [with(&[field, &unicode])];
    let root = put(work.path(), "a.zip", &zip_of(b"", &item, b""));
    let now = change(&p, work.path(), &root, &Changes::default());
    assert!(now == zip_of(b"", &item, b""));

    let now = change(&p, work.path(), &root, &renamed(&root, &[("한글", "글")]));
    let new = Raw {
        name: "글".into(),
        flags: 1 << 11,
        // The flag says so of the comment as well.
        comment: "설명".into(),
        ..with(&[field])
    };
    assert!(now == zip_of(b"", &[new], b""));
}

/// A program that unpacks itself, whose zip says where its items are in one of two ways.
#[test]
fn the_comment_and_what_is_in_front_stay() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let front = [&b"MZ"[..], &noise(5_000)].concat();
    let items = [raw("a", b"1"), raw("b", b"2")];
    let comment = korean("받은 파일");
    let inside = zip_of(&front, &items, &comment);
    let beside = [&front[..], &zip_of(b"", &items, &comment)].concat();
    for (name, zip) in [("inside.exe.zip", inside), ("beside.exe.zip", beside)] {
        let root = put(work.path(), name, &zip);
        let now = change(&p, work.path(), &root, &gone(&root, &["a"]));
        assert!(now == zip_of(&front, &items[1..], &comment), "{name}");
        assert_eq!(read(&p, &at(&root, "b")).expect("read"), b"2");
        // The last one goes as well, and the program is still there.
        let now = change(&p, work.path(), &root, &gone(&root, &["b"]));
        assert!(now.starts_with(&front) && now.ends_with(&comment), "{name}");
        assert_eq!(tree(&p, &root), [""; 0]);
    }
}

#[test]
fn an_item_that_is_gone_leaves_no_bytes() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    // The last of two items of one name is the one that shows.
    let items = [
        raw("secret.txt", b"an old secret"),
        raw("other", b"other"),
        raw("secret.txt", b"a new secret"),
    ];
    let root = put(work.path(), "a.zip", &zip_of(b"", &items, b""));
    let now = change(&p, work.path(), &root, &gone(&root, &["secret.txt"]));
    assert!(now == zip_of(b"", &items[1..2], b""));
}

/// What is not in a listing goes with what it is of.
#[test]
fn what_macos_has_of_an_item_goes_with_it() {
    let work = tempfile::tempdir().expect("a folder");
    let names = [
        "d/",
        "d/a.txt",
        "d/.DS_Store",
        "__MACOSX/d/._a.txt",
        "b.txt",
        "__MACOSX/._b.txt",
        "._b.txt",
        "._alone",
    ];
    let items = names.map(|name| raw(name, name.as_bytes()));
    let after = |hide: bool, changes: &dyn Fn(&VPath) -> Changes| {
        let p = provider(work.path());
        let show = |hide_mac_files| {
            p.set_options(Options {
                hide_mac_files,
                ..Options::default()
            });
        };
        let root = put(work.path(), "a.zip", &zip_of(b"", &items, b""));
        show(hide);
        change(&p, work.path(), &root, &changes(&root));
        show(false);
        tree(&p, &root)
    };
    assert_eq!(
        after(true, &|root| gone(root, &["d"])),
        [
            "b.txt",
            "__MACOSX/",
            "__MACOSX/._b.txt",
            "._b.txt",
            "._alone"
        ]
    );
    assert_eq!(
        after(true, &|root| renamed(
            root,
            &[("b.txt", "d/c.txt"), ("d/a.txt", "a")]
        )),
        [
            "d/",
            "d/.DS_Store",
            "d/c.txt",
            "d/._c.txt",
            "a",
            "__MACOSX/",
            "__MACOSX/._a",
            "__MACOSX/d/",
            "__MACOSX/d/._c.txt",
            "._alone",
        ]
    );
    // Where they show, each is an item of its own.
    assert_eq!(
        after(false, &|root| gone(root, &["d", "b.txt"])),
        [
            "__MACOSX/",
            "__MACOSX/d/",
            "__MACOSX/d/._a.txt",
            "__MACOSX/._b.txt",
            "._b.txt",
            "._alone",
        ]
    );
}

#[test]
fn a_folder_that_was_never_named_can_be_renamed_and_removed() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let items = ["a/b/x", "a/y", "c/z"].map(|name| raw(name, name.as_bytes()));
    let zip = zip_of(b"", &items, b"");
    let root = put(work.path(), "a.zip", &zip);
    change(&p, work.path(), &root, &renamed(&root, &[("a", "k/n")]));
    assert_eq!(
        tree(&p, &root),
        ["k/", "k/n/", "k/n/b/", "k/n/b/x", "k/n/y", "c/", "c/z"]
    );
    change(&p, work.path(), &root, &gone(&root, &["k/n"]));
    // The folder it was in is still there.
    assert_eq!(tree(&p, &root), ["c/", "c/z", "k/"]);

    // So is one whose last file goes, or moves.
    let root = put(work.path(), "b.zip", &zip);
    let changes = Changes {
        gone: vec![at(&root, "a/b/x")],
        ..renamed(&root, &[("c/z", "a/z"), ("a", "n")])
    };
    change(&p, work.path(), &root, &changes);
    assert_eq!(tree(&p, &root), ["n/", "n/y", "n/b/", "a/", "a/z", "c/"]);
}

#[test]
fn items_added_read_back_beside_the_old_ones() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let items = [raw(korean("한글.txt"), b"old"), raw("b", b"2")];
    let root = put(work.path(), "a.zip", &zip_of(b"MZ", &items, b"comment"));
    let changes = Changes {
        gone: vec![at(&root, "b")],
        ..adding()
    };
    let mut to = begin(&p, work.path(), &root, &changes).expect("begun");
    dir(&mut *to, "새 폴더");
    file(&mut *to, "새 폴더/한글.txt", b"new");
    let bad = make::entry("bad", rf_core::EntryKind::File, 1 << 20);
    let failed = to.file(
        &path("bad"),
        &bad,
        None,
        &mut make::Breaks { left: 700_000 },
    );
    assert!(matches!(failed, Err(PackError::Item(_))));
    file(&mut *to, "b", &noise(100_000));
    end(to);
    let now = replace(&p, work.path(), &root);
    assert!(now.starts_with(b"MZPK\x03\x04") && now.ends_with(b"\x07\0comment"));
    assert_eq!(
        tree(&p, &root),
        ["한글.txt", "새 폴더/", "새 폴더/한글.txt", "b"]
    );
    assert_eq!(read(&p, &at(&root, "한글.txt")).expect("read"), b"old");
    assert_eq!(
        read(&p, &at(&root, "새 폴더/한글.txt")).expect("read"),
        b"new"
    );
    assert!(read(&p, &at(&root, "b")).expect("read") == noise(100_000));

    // The library reads its list as well, and so more than once.
    for round in 0..3 {
        let mut to = begin(&p, work.path(), &root, &adding()).expect("begun");
        file(&mut *to, &format!("r{round}"), b"again");
        end(to);
        replace(&p, work.path(), &root);
    }
    let bytes = std::fs::read(work.path().join("a.zip")).expect("there");
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).expect("a zip");
    assert_eq!(zip.len(), 7);
    let mut last = Vec::new();
    std::io::copy(&mut zip.by_name("r2").expect("there"), &mut last).expect("read");
    assert_eq!(last, b"again");
}

/// The sum and the sizes behind an item come with it, in each of the four ways they are written.
#[test]
fn an_item_whose_sizes_follow_it_is_whole() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let bytes = b"0123456789";
    let sum = crc32fast::hash(bytes).to_le_bytes();
    let short = [sum, 10_u32.to_le_bytes(), 10_u32.to_le_bytes()].concat();
    let long = [&sum[..], &10_u64.to_le_bytes(), &10_u64.to_le_bytes()].concat();
    let mark = b"PK\x07\x08".to_vec();
    let behind = [
        [mark.clone(), short.clone()].concat(),
        [mark, long.clone()].concat(),
        short,
        long,
        // A program that forgot them.
        Vec::new(),
    ];
    for behind in behind {
        let item = Raw {
            flags: 8,
            behind,
            ..raw("b", bytes)
        };
        let items = [raw("a", b"1"), item, raw("c", b"3")];
        let root = put(work.path(), "a.zip", &zip_of(b"", &items, b""));
        let now = change(&p, work.path(), &root, &gone(&root, &["a"]));
        assert!(
            now == zip_of(b"", &items[1..], b""),
            "{:?}",
            items[1].behind
        );
        let now = change(&p, work.path(), &root, &renamed(&root, &[("b", "bb")]));
        let new = Raw {
            name: b"bb".to_vec(),
            ..items[1].clone()
        };
        assert!(now == zip_of(b"", &[new, items[2].clone()], b""));
    }
}

#[test]
fn a_locked_zip_takes_more_with_its_password() {
    let work = tempfile::tempdir().expect("a folder");
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::DEFAULT
        .compression_method(CompressionMethod::Deflated)
        .with_aes_encryption(AesMode::Aes256, "비밀");
    for name in ["a", "b"] {
        zip.start_file(name, options).expect("started");
        zip.write_all(name.repeat(1000).as_bytes())
            .expect("written");
    }
    let zip = zip.finish().expect("made").into_inner();
    let p = provider(work.path());
    let root = put(work.path(), "a.zip", &zip);
    // To take one out or to give one a name needs no password.
    let changes = Changes {
        gone: vec![at(&root, "a")],
        ..renamed(&root, &[("b", "c")])
    };
    change(&p, work.path(), &root, &changes);
    assert_eq!(tree(&p, &root), ["c"]);

    let refused = begin(&p, work.path(), &root, &adding()).map(drop);
    assert_eq!(kind(refused), ErrorKind::PasswordNeeded);
    p.unlock(&root, &Password::new("비밀")).expect("right");
    let mut to = begin(&p, work.path(), &root, &adding()).expect("begun");
    file(&mut *to, "new", b"new");
    end(to);
    replace(&p, work.path(), &root);
    let item = at(&root, "new");
    let there = p.stat(&item).expect("there");
    assert!(there.attributes.contains(Attributes::ENCRYPTED));
    assert_eq!(read(&p, &item).expect("read"), b"new");
    let old = read(&p, &at(&root, "c")).expect("read");
    assert_eq!(old, "b".repeat(1000).as_bytes());
}

/// More items than the short count can say, before and after.
#[test]
fn many_items_come_and_go() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for n in 0..65_530 {
        let options = SimpleFileOptions::DEFAULT.compression_method(CompressionMethod::Stored);
        zip.start_file(n.to_string(), options).expect("started");
    }
    let root = put(
        work.path(),
        "a.zip",
        &zip.finish().expect("made").into_inner(),
    );
    let mut to = begin(&p, work.path(), &root, &adding()).expect("begun");
    for n in 0..10 {
        file(&mut *to, &format!("new{n}"), b"x");
    }
    end(to);
    replace(&p, work.path(), &root);
    let count = || common::list(&p, &root).expect("listed").len();
    assert_eq!(count(), 65_540);
    let names: Vec<String> = (0..100).map(|n| n.to_string()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let now = change(&p, work.path(), &root, &gone(&root, &names));
    assert_eq!(count(), 65_440);
    assert_eq!(read(&p, &at(&root, "new9")).expect("read"), b"x");
    let large = b"PK\x06\x07";
    assert!(!now.windows(4).any(|four| four == large), "no need of it");
}

/// The numbers over 4 GB of an item are in an extra field, and one of them is where it is.
#[test]
fn an_item_with_large_numbers_stays_whole() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let items = [raw("a", b"1"), raw("b", b"22")];
    let (bodies, mut records) = parts_of(&items, 0);
    let place = u64::try_from(bodies[0].len()).expect("small");
    let field = [
        &b"\x01\0\x18\0"[..],
        &2_u64.to_le_bytes(),
        &2_u64.to_le_bytes(),
        &place.to_le_bytes(),
    ]
    .concat();
    records[1][20..28].fill(0xff);
    records[1][42..46].fill(0xff);
    records[1][30] = u8::try_from(field.len()).expect("short");
    records[1].extend(field);
    let list = records.concat();
    let mut zip = bodies.concat();
    let at_list = u32::try_from(zip.len()).expect("small").to_le_bytes();
    let len = u32::try_from(list.len()).expect("small").to_le_bytes();
    zip.extend(list);
    zip.extend(
        [
            &b"PK\x05\x06\0\0\0\0\x02\0\x02\0"[..],
            &len,
            &at_list,
            &[0, 0],
        ]
        .concat(),
    );
    let root = put(work.path(), "a.zip", &zip);
    assert_eq!(read(&p, &at(&root, "b")).expect("read"), b"22");
    change(&p, work.path(), &root, &gone(&root, &["a"]));
    assert_eq!(read(&p, &at(&root, "b")).expect("read"), b"22");
    change(&p, work.path(), &root, &renamed(&root, &[("b", "한글")]));
    assert_eq!(read(&p, &at(&root, "한글")).expect("read"), b"22");
}

#[test]
fn what_cannot_be_changed_says_so() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let zip = zip_of(b"", &[raw("a", b"1")], b"");
    let root = put(work.path(), "a.zip", &zip);
    assert!(p.repacks(&root));
    let missing = begin(&p, work.path(), &root, &gone(&root, &["b"])).map(drop);
    assert_eq!(kind(missing), ErrorKind::NotFound);

    // Two items in the same bytes, which would become more with each change.
    let (bodies, records) = parts_of(&[raw("a", b"1"), raw("b", b"1")], 0);
    let mut twice = bodies[0].clone();
    let mut second = records[1].clone();
    second[42..46].fill(0);
    let list = [&records[0][..], &second].concat();
    let numbers = [list.len(), twice.len()].map(|n| u32::try_from(n).expect("small"));
    twice.extend(list);
    twice.extend(b"PK\x05\x06\0\0\0\0\x02\0\x02\0");
    twice.extend(numbers.map(u32::to_le_bytes).concat());
    twice.extend([0, 0]);
    let trick = put(work.path(), "trick.zip", &twice);
    let refused = begin(&p, work.path(), &trick, &Changes::default()).map(drop);
    assert_eq!(kind(refused), ErrorKind::Damaged);

    // One in another archive, one in parts, and a format that is only read.
    let outer = put(
        work.path(),
        "outer.zip",
        &zip_of(b"", &[raw("in.zip", &zip)], b""),
    );
    let inner = VPath::archive(&at(&outer, "in.zip"));
    assert_eq!(tree(&p, &inner), ["a"]);
    put(work.path(), "p.zip.001", &zip[..20]);
    put(work.path(), "p.zip.002", &zip[20..]);
    let parted = VPath::local(work.path().join("p.zip.001")).expect("a path");
    let parted = VPath::archive(&parted);
    assert_eq!(tree(&p, &parted), ["a"]);
    let packed = put(work.path(), "a.txt.gz", &common::gzip(b"text"));
    for root in [inner, parted, packed] {
        assert!(!p.repacks(&root), "{root}");
        let refused = begin(&p, work.path(), &root, &Changes::default()).map(drop);
        assert_eq!(kind(refused), ErrorKind::ReadOnly, "{root}");
    }
}

/// The user said what the names are in, and the change goes by what they see.
#[test]
fn a_change_goes_by_the_names_that_show() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let (name, _, _) = encoding_rs::SHIFT_JIS.encode("日本/語.txt");
    let items = [raw(name.into_owned(), b"1"), raw("b", b"2")];
    let root = put(work.path(), "a.zip", &zip_of(b"", &items, b""));
    let file = root.holder().expect("a file");
    p.set_encoding(&file, NameEncoding::Japanese);
    assert_eq!(tree(&p, &root), ["日本/", "日本/語.txt", "b"]);
    change(&p, work.path(), &root, &renamed(&root, &[("日本", "x")]));
    assert_eq!(tree(&p, &root), ["x/", "x/語.txt", "b"]);
}
