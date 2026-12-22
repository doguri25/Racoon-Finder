//! 7z archives, made by 7-Zip 23.01 (`tests/data/README.md`): one for each way it packs.

mod common;

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, SystemTime};

use common::{at, data, kind, list, noise, provider, put, read, take, tree};
use rf_archive::ArchiveProvider;
use rf_core::{Attributes, EntryKind, ErrorKind, VPath};
use rf_vfs::{CancelToken, Password, Provider};

/// The files that are in each of them.
fn files() -> [(&'static str, Vec<u8>); 5] {
    let lines: Vec<_> = (1..=400)
        .map(|line| format!("line {line} of the text\n"))
        .collect();
    let calls = (0..500_i32)
        .flat_map(|call| {
            let [a, b, c, d] = (0x4000 - 7 * call).to_le_bytes();
            [0x55, 0xe8, a, b, c, d, 0x5d, 0xc3]
        })
        .collect();
    [
        ("docs/none.txt", Vec::new()),
        ("docs/text.txt", lines.concat().into_bytes()),
        ("one.txt", b"one".to_vec()),
        ("사진 모음.txt", "한글 이름".into()),
        ("calls.exe", calls),
    ]
}

fn check(p: &ArchiveProvider, root: &VPath, name: &str) {
    let mut paths = tree(p, root);
    paths.sort();
    let expected = [
        "calls.exe",
        "docs/",
        "docs/empty/",
        "docs/none.txt",
        "docs/text.txt",
        "link",
        "one.txt",
        "사진 모음.txt",
    ];
    assert_eq!(paths, expected, "{name}");
    for (path, bytes) in files() {
        let entry = p.stat(&at(root, path)).expect("there");
        assert_eq!(entry.size, bytes.len() as u64, "{name} {path}");
        assert!(
            read(p, &at(root, path)).expect("read") == bytes,
            "{name} {path}"
        );
    }
    let link = p.read_link(&at(root, "link")).expect("a link").target;
    assert_eq!(link, Path::new("docs").join("text.txt"), "{name}");
}

#[test]
fn a_7z_lists_and_reads_with_and_without_a_password() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    for name in [
        "solid", "blocks", "ppmd", "bzip2", "deflate", "copy", "bcj2",
    ] {
        check(&p, &take(dir.path(), &format!("7z/{name}.7z")), name);
    }

    let root = take(dir.path(), "7z/locked.7z");
    let text = at(&root, "docs/text.txt");
    let entry = p.stat(&text).expect("there");
    assert!(entry.attributes.contains(Attributes::ENCRYPTED));
    assert_eq!(kind(p.open_read(&text)), ErrorKind::PasswordNeeded);
    // An empty file has nothing to lock.
    assert_eq!(read(&p, &at(&root, "docs/none.txt")).expect("read"), b"");
    let unlock = |word: &str| p.unlock(&root, &Password::new(word));
    assert_eq!(kind(unlock("other")), ErrorKind::PasswordWrong);
    assert_eq!(kind(p.open_read(&text)), ErrorKind::PasswordNeeded);
    unlock("secret").expect("it is the one");
    check(&p, &root, "locked");
}

#[test]
fn a_7z_keeps_times_and_attributes_and_seeks() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let root = take(dir.path(), "7z/solid.7z");
    let one = p.stat(&at(&root, "one.txt")).expect("there");
    let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_714_979_289);
    assert_eq!(one.modified, Some(when));
    assert!(one.attributes.contains(Attributes::READONLY));
    assert!(!one.attributes.contains(Attributes::ENCRYPTED));
    let link = p.stat(&at(&root, "link")).expect("there");
    assert_eq!(link.kind, EntryKind::Symlink);

    let calls = &files()[4].1;
    let mut opened = p.open_read(&at(&root, "calls.exe")).expect("open");
    for from in [3_990, 5, 2_000] {
        let mut ten = [0; 10];
        opened.seek(SeekFrom::Start(from as u64)).expect("sought");
        opened.read_exact(&mut ten).expect("read");
        assert_eq!(ten, calls[from..from + 10], "{from}");
    }
}

#[test]
fn a_7z_with_a_locked_list_asks_before_it_lists() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let root = take(dir.path(), "7z/hidden.7z");
    let error = list(&p, &root).expect_err("locked");
    assert_eq!(error.kind(), ErrorKind::PasswordNeeded);
    // The path of the error is one the password can be given for.
    let rf_core::Error::Io { path, .. } = error else {
        panic!("{error}");
    };
    assert_eq!(path, root);
    let unlock = |path: &VPath, word: &str| p.unlock(path, &Password::new(word));
    assert_eq!(kind(unlock(&path, "other")), ErrorKind::PasswordWrong);
    assert_eq!(kind(list(&p, &root)), ErrorKind::PasswordNeeded);
    // One for an item in it does as well.
    unlock(&at(&root, "docs/text.txt"), "secret").expect("it is the one");
    check(&p, &root, "hidden");
    // The password is for the archive as it is now, and for one that takes its place.
    take(dir.path(), "7z/hidden.7z");
    check(&p, &root, "hidden");
}

/// The end of a locked archive is damaged: with the right password that is what is said, once
/// something of it was right.
#[test]
fn a_damaged_item_behind_a_right_one_is_not_a_wrong_password() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut bytes = std::fs::read(data("7z/locked.7z")).expect("it comes with the tests");
    // Far in what is packed, which begins at 32; the list is behind it, from about 1100.
    bytes[900] ^= 1;
    let root = put(dir.path(), "damaged.7z", &bytes);
    p.unlock(&root, &Password::new("secret"))
        .expect("it is the one");
    let all: Vec<_> = files().map(|(path, _)| read(&p, &at(&root, path))).into();
    let kinds: Vec<_> = all.into_iter().filter_map(Result::err).collect();
    assert!(!kinds.is_empty());
    for error in kinds {
        assert_eq!(error.kind(), ErrorKind::Damaged);
    }
}

/// Files that are packed as one: a wrong byte of one makes nothing behind it wrong, when what is
/// packed there does not look back at it.
#[test]
fn what_is_packed_behind_a_damaged_item_is_right() {
    let dir = tempfile::tempdir().expect("a folder");
    let whole = std::fs::read(data("7z/noise.7z")).expect("it comes with the tests");
    let all = noise(3_000);
    let files = ["a", "b", "c"].into_iter().zip(all.chunks(1_000));
    for (damaged, bytes) in files.clone() {
        let from = whole.windows(800).position(|there| *there == bytes[..800]);
        let mut whole = whole.clone();
        whole[from.expect("as it is") + 500] ^= 1;
        let root = put(dir.path(), "damaged.7z", &whole);
        let p = provider(dir.path());
        // One by one, and as a job reads them.
        for as_job in [false, true] {
            let held = as_job.then(|| p.reading(&[&root], false, &CancelToken::new()));
            for (name, bytes) in files.clone() {
                let read = read(&p, &at(&root, name));
                if name == damaged {
                    assert_eq!(kind(read), ErrorKind::Damaged, "{name}");
                } else {
                    assert!(read.expect("read") == bytes, "{name} with {damaged}");
                }
            }
            drop(held);
        }
    }
}

/// Whatever a 7z says, it is listed and read or refused.
#[test]
fn bad_bytes_are_an_error_not_a_panic() {
    let dir = tempfile::tempdir().expect("a folder");
    let try_out = |bytes: &[u8]| {
        let p = provider(dir.path());
        let root = put(dir.path(), "bad.7z", bytes);
        for entry in list(&p, &root).unwrap_or_default() {
            let path = root.join(&entry.name).expect("a name that can be");
            let _ = read(&p, &path);
            let _ = p.read_link(&path);
            let _ = list(&p, &path);
        }
    };
    let good = std::fs::read(data("7z/bcj2.7z")).expect("it comes with the tests");
    for len in (0..good.len()).step_by(7) {
        try_out(&good[..len]);
    }
    let mut bad = good.clone();
    for (at, &byte) in good.iter().enumerate() {
        bad[at] = byte ^ [0x01, 0x80, 0xff][at % 3];
        try_out(&bad);
        bad[at] = byte;
    }
}
