//! 7z archives that are changed: what stays is as it was, what is added reads beside it.

mod common;
mod make;

use std::io::Cursor;
use std::path::Path;

use common::{at, data, kind, noise, provider, put, read, take, tree};
use make::{adding, again, begin, change, dir, end, file, gone, renamed, replace};
use rf_archive::ArchiveProvider;
use rf_core::{Attributes, ErrorKind, VPath};
use rf_vfs::{Changes, Lock, PackFormat, PackHow, Password, Provider, Strength};

/// What the files of a 7z are packed in, behind its head.
fn blocks(archive: &[u8]) -> &[u8] {
    let password = "secret".into();
    let list = sevenz_rust2::Archive::read(&mut Cursor::new(archive), &password);
    let len = list.expect("a 7z").pack_sizes().iter().sum::<u64>();
    &archive[32..32 + usize::try_from(len).expect("small")]
}

/// Whether `part` is somewhere in `whole`.
fn is_in(part: &[u8], whole: &[u8]) -> bool {
    whole.windows(part.len()).any(|at| at == part)
}

fn how(lock: Lock) -> PackHow {
    PackHow {
        format: PackFormat::SevenZ,
        lock,
        ..PackHow::default()
    }
}

fn locked(names: bool) -> Lock {
    Lock::With {
        password: Password::new("비밀"),
        names,
    }
}

fn holds(p: &ArchiveProvider, root: &VPath, name: &str, bytes: &[u8]) {
    let there = read(p, &at(root, name)).unwrap_or_else(|error| panic!("{name}: {error}"));
    assert!(there == bytes, "{name}");
}

/// The files of the samples, which 7-Zip packed in each of its ways.
fn calls() -> Vec<u8> {
    let call = |call: i32| {
        let [a, b, c, d] = (0x4000 - 7 * call).to_le_bytes();
        [0x55, 0xe8, a, b, c, d, 0x5d, 0xc3]
    };
    (0..500).flat_map(call).collect()
}

fn text() -> Vec<u8> {
    let lines = (1..=400).map(|line| format!("line {line} of the text\n"));
    lines.collect::<String>().into_bytes()
}

#[test]
fn a_rename_changes_the_list_alone() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    for name in [
        "bcj2", "blocks", "bzip2", "copy", "deflate", "locked", "ppmd", "solid",
    ] {
        let name = format!("7z/{name}.7z");
        let root = take(work.path(), &name);
        let old = std::fs::read(data(&name)).expect("there");
        let to = [("docs", "문서"), ("one.txt", "문서/하나.txt")];
        let now = change(&p, work.path(), &root, &renamed(&root, &to));
        assert!(blocks(&now) == blocks(&old), "{name}");
        let mut names = tree(&p, &root);
        names.sort();
        let expected = [
            "calls.exe",
            "link",
            "문서/",
            "문서/empty/",
            "문서/none.txt",
            "문서/text.txt",
            "문서/하나.txt",
            "사진 모음.txt",
        ];
        assert_eq!(names, expected, "{name}");
        if name.contains("locked") {
            p.unlock(&root, &Password::new("secret")).expect("right");
        }
        holds(&p, &root, "문서/text.txt", &text());
        holds(&p, &root, "문서/하나.txt", b"one");
        holds(&p, &root, "calls.exe", &calls());
    }
}

/// Ten files, each a block of its own as they are large.
#[test]
fn a_block_with_nothing_gone_is_not_packed_again() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let (mut to, root) = begin(work.path(), "a.7z", &how(Lock::None));
    let large = noise(5 << 20);
    for name in ["a.jpg", "b.jpg", "c.jpg"] {
        file(&mut *to, name, &[name.as_bytes(), &large].concat());
    }
    file(&mut *to, "small.txt", b"small");
    file(&mut *to, "other.txt", b"other");
    end(to);
    let old = std::fs::read(work.path().join("a.7z")).expect("there");
    let changes = gone(&root, &["b.jpg", "other.txt"]);
    let now = change(&p, work.path(), &root, &changes);
    let len = (5 << 20) + 5;
    // They are stored, so where each is is known.
    assert!(now[32..32 + len] == old[32..32 + len]);
    assert!(now[32 + len..32 + 2 * len] == old[32 + 2 * len..32 + 3 * len]);
    assert!(!is_in(b"b.jpg", &now[..100]));
    assert!(now.len() < 2 * len + 500, "{}", now.len());
    assert_eq!(tree(&p, &root), ["a.jpg", "c.jpg", "small.txt"]);
    holds(&p, &root, "c.jpg", &[b"c.jpg", &large[..]].concat());
    holds(&p, &root, "small.txt", b"small");
}

#[test]
fn one_item_goes_out_of_a_solid_block() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    for name in [
        "bcj2", "blocks", "bzip2", "copy", "deflate", "locked", "hidden", "ppmd", "solid",
    ] {
        let root = take(work.path(), &format!("7z/{name}.7z"));
        let has_lock = ["locked", "hidden"].contains(&name);
        if has_lock {
            let changes = gone(&root, &["calls.exe"]);
            let refused = again(&p, work.path(), &root, &changes).map(drop);
            assert_eq!(kind(refused), ErrorKind::PasswordNeeded, "{name}");
            p.unlock(&root, &Password::new("secret")).expect("right");
        }
        let changes = Changes {
            gone: vec![at(&root, "calls.exe"), at(&root, "docs/empty")],
            ..renamed(&root, &[("docs/text.txt", "글.txt")])
        };
        change(&p, work.path(), &root, &changes);
        let mut names = tree(&p, &root);
        names.sort();
        let expected = [
            "docs/",
            "docs/none.txt",
            "link",
            "one.txt",
            "글.txt",
            "사진 모음.txt",
        ];
        assert_eq!(names, expected, "{name}");
        holds(&p, &root, "글.txt", &text());
        holds(&p, &root, "one.txt", b"one");
        holds(&p, &root, "docs/none.txt", b"");
        holds(&p, &root, "사진 모음.txt", "한글 이름".as_bytes());
        let link = p.read_link(&at(&root, "link")).expect("a link").target;
        assert_eq!(link, Path::new("docs").join("text.txt"), "{name}");
        let item = p.stat(&at(&root, "one.txt")).expect("there");
        let there = item.attributes.contains(Attributes::ENCRYPTED);
        assert_eq!(there, has_lock, "{name}");
        // Someone who has the archive alone.
        let other = provider(work.path());
        let opened = read(&other, &at(&root, "one.txt"));
        if has_lock {
            assert_eq!(kind(opened), ErrorKind::PasswordNeeded, "{name}");
        } else {
            assert_eq!(opened.expect("read"), b"one", "{name}");
        }
    }
}

#[test]
fn a_locked_7z_stays_locked() {
    let work = tempfile::tempdir().expect("a folder");
    for names in [false, true] {
        let p = provider(work.path());
        let _ = std::fs::remove_file(work.path().join("a.7z"));
        let (mut to, root) = begin(work.path(), "a.7z", &how(locked(names)));
        for name in ["one.txt", "two.txt"] {
            file(&mut *to, name, name.repeat(100).as_bytes());
        }
        end(to);
        if !names {
            // The names are there to see and to change, but nothing is added without the password.
            change(
                &p,
                work.path(),
                &root,
                &renamed(&root, &[("one.txt", "하나.txt")]),
            );
            let refused = again(&p, work.path(), &root, &adding()).map(drop);
            assert_eq!(kind(refused), ErrorKind::PasswordNeeded);
        }
        p.unlock(&root, &Password::new("비밀")).expect("right");
        let changes = Changes {
            gone: vec![at(&root, "two.txt")],
            ..adding()
        };
        let mut to = again(&p, work.path(), &root, &changes).expect("begun");
        file(&mut *to, "added.txt", b"added");
        file(&mut *to, "large.jpg", &noise(5 << 20));
        end(to);
        let now = replace(&p, work.path(), &root);
        let first = if names { "one.txt" } else { "하나.txt" };
        assert_eq!(tree(&p, &root), [first, "large.jpg", "added.txt"]);
        holds(&p, &root, first, "one.txt".repeat(100).as_bytes());
        holds(&p, &root, "added.txt", b"added");
        assert!(!is_in(&noise(5 << 20)[..32], &now[..200]), "{names}");
        let wide: Vec<_> = "added".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(!names || !is_in(&wide, &now[now.len() - 1000..]));

        let other = provider(work.path());
        let listed = common::list(&other, &root).map(|_| ());
        if names {
            assert_eq!(kind(listed), ErrorKind::PasswordNeeded);
            continue;
        }
        listed.expect("listed");
        for name in [first, "large.jpg", "added.txt"] {
            let opened = read(&other, &at(&root, name));
            assert_eq!(kind(opened), ErrorKind::PasswordNeeded, "{name}");
        }
    }
}

#[test]
fn empty_files_and_folders_stay() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let (mut to, root) = begin(work.path(), "a.7z", &how(Lock::None));
    dir(&mut *to, "d");
    file(&mut *to, "d/none", b"");
    file(&mut *to, "d/a", b"a");
    dir(&mut *to, "d/empty");
    file(&mut *to, "none", b"");
    file(&mut *to, "b", b"b");
    end(to);
    change(&p, work.path(), &root, &gone(&root, &["d/a"]));
    let sorted = || {
        let mut names = tree(&p, &root);
        names.sort();
        names
    };
    assert_eq!(sorted(), ["b", "d/", "d/empty/", "d/none", "none"]);
    let time = p.stat(&at(&root, "d/empty")).expect("there").modified;
    assert_eq!(time, make::entry("d", rf_core::EntryKind::Dir, 0).modified);

    // With nothing in it that has bytes, and with nothing in it.
    change(&p, work.path(), &root, &gone(&root, &["b", "d/none"]));
    assert_eq!(sorted(), ["d/", "d/empty/", "none"]);
    holds(&p, &root, "none", b"");
    change(&p, work.path(), &root, &gone(&root, &["d", "none"]));
    assert_eq!(sorted(), [""; 0]);
    let mut to = again(&p, work.path(), &root, &adding()).expect("begun");
    file(&mut *to, "new", b"new");
    end(to);
    replace(&p, work.path(), &root);
    holds(&p, &root, "new", b"new");
}

/// A block that is stored stays stored, and one that is packed is packed.
#[test]
fn what_stays_of_a_block_is_packed_as_it_was() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let text = b"the same again ".repeat(5000);
    for (strength, least, most) in [
        (Strength::Store, 2 * text.len(), 3 * text.len()),
        (Strength::Fast, 0, text.len() / 10),
    ] {
        let how = PackHow {
            strength,
            ..how(Lock::None)
        };
        let _ = std::fs::remove_file(work.path().join("a.7z"));
        let (mut to, root) = begin(work.path(), "a.7z", &how);
        for name in ["a", "b", "c"] {
            file(&mut *to, name, &text);
        }
        end(to);
        let now = change(&p, work.path(), &root, &gone(&root, &["b"]));
        assert!((least..most).contains(&now.len()), "{}", now.len());
        holds(&p, &root, "c", &text);
    }
}

/// What cannot be read cannot be packed again, and the rest of the archive is as it was.
#[test]
fn a_damaged_item_is_not_passed_off_as_a_right_one() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let how = PackHow {
        strength: Strength::Store,
        ..how(Lock::None)
    };
    let (mut to, _) = begin(work.path(), "a.7z", &how);
    for name in ["first", "second", "third"] {
        file(&mut *to, name, name.repeat(1000).as_bytes());
    }
    end(to);
    let mut bytes = std::fs::read(work.path().join("a.7z")).expect("there");
    bytes[32 + 5000 + 100] ^= 1;
    let root = put(work.path(), "b.7z", &bytes);
    let refused = again(&p, work.path(), &root, &gone(&root, &["first"])).map(drop);
    assert_eq!(kind(refused), ErrorKind::Damaged);
    // The damaged one can go, and a name can change: the sum of it stays wrong.
    let to = renamed(&root, &[("second", "zweite")]);
    change(&p, work.path(), &root, &to);
    assert_eq!(kind(read(&p, &at(&root, "zweite"))), ErrorKind::Damaged);
    change(&p, work.path(), &root, &gone(&root, &["zweite"]));
    holds(&p, &root, "first", "first".repeat(1000).as_bytes());
    holds(&p, &root, "third", "third".repeat(1000).as_bytes());
}
