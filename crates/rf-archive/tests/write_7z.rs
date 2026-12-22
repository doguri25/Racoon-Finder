//! 7z archives this app makes, read again by it.

mod common;
mod make;

use std::io;
use std::path::Path;

use common::{at, kind, noise, provider, read, tree};
use make::{Breaks, begin, dir, end, entry, file, path};
use rf_core::{Attributes, EntryKind, ErrorKind, VPath};
use rf_vfs::{
    CancelToken, LinkTarget, LocalProvider, Lock, MakeMode, PackError, PackFormat, PackHow,
    Password, Provider, Strength,
};

fn how(lock: Lock) -> PackHow {
    PackHow {
        format: PackFormat::SevenZ,
        lock,
        ..PackHow::default()
    }
}

fn locked(names: bool) -> Lock {
    Lock::With {
        password: Password::new("비밀 secret"),
        names,
    }
}

#[test]
fn a_7z_holds_what_was_put_in() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let (mut to, root) = begin(work.path(), "a.7z", &how(Lock::None));
    dir(&mut *to, "사진");
    dir(&mut *to, "사진/빈 폴더");
    file(&mut *to, "사진/여름.txt", b"summer");
    file(&mut *to, "사진/여름.jpg", b"packed");
    file(&mut *to, "none", b"");
    let run = entry("run.sh", EntryKind::File, 5);
    to.file(&path("run.sh"), &run, Some(0o755), &mut &b"#!/sh"[..])
        .expect("written");
    let link = entry("link", EntryKind::Symlink, 0);
    let target = LinkTarget {
        target: "사진/여름.txt".into(),
        is_dir: false,
    };
    to.link(&path("link"), &link, &target).expect("written");
    let large = noise(5 << 20);
    file(&mut *to, "large", &large);
    end(to);

    let mut names = tree(&p, &root);
    names.sort();
    let mut all = [
        "large",
        "link",
        "none",
        "run.sh",
        "사진/",
        "사진/빈 폴더/",
        "사진/여름.jpg",
        "사진/여름.txt",
    ];
    all.sort_unstable();
    assert_eq!(names, all);
    for (name, bytes) in [
        ("사진/여름.txt", &b"summer"[..]),
        ("사진/여름.jpg", b"packed"),
        ("run.sh", b"#!/sh"),
        ("link", b"summer"),
        ("none", b""),
        ("large", &large),
    ] {
        assert!(read(&p, &at(&root, name)).expect("read") == bytes, "{name}");
    }
    let link = p.read_link(&at(&root, "link")).expect("a link");
    assert_eq!(link.target, Path::new("사진/여름.txt"));
    for name in ["사진", "사진/여름.txt", "run.sh", "link", "none", "large"] {
        let there = p.stat(&at(&root, name)).expect("there");
        assert_eq!(there.modified, run.modified, "{name}");
    }
    assert_eq!(p.extras(&at(&root, "run.sh")).mode, Some(0o755));
}

#[test]
fn small_files_share_a_block() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let text = noise(20_000);
    let mut sizes = Vec::new();
    for strength in [
        Strength::Store,
        Strength::Fast,
        Strength::Normal,
        Strength::Best,
    ] {
        let how = PackHow {
            strength,
            ..how(Lock::None)
        };
        let name = format!("{strength:?}.7z");
        let (mut to, root) = begin(work.path(), &name, &how);
        for n in 0..10 {
            file(&mut *to, &format!("{n}.txt"), &text);
        }
        end(to);
        for n in 0..10 {
            let bytes = read(&p, &at(&root, &format!("{n}.txt")));
            assert!(bytes.expect("read") == text);
        }
        sizes.push(p.packed_size(&root).expect("known"));
    }
    // What is the same in ten files is there once.
    assert!(sizes[0] > 200_000, "{sizes:?}");
    assert!(sizes[1..].iter().all(|&size| size < 40_000), "{sizes:?}");
}

/// The password opens the items; the names are there for all to see.
#[test]
fn a_locked_7z_opens_with_its_password_alone() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let (mut to, root) = begin(work.path(), "a.7z", &how(locked(false)));
    file(&mut *to, "a.txt", b"text");
    file(&mut *to, "a.jpg", b"picture");
    file(&mut *to, "none", b"");
    file(&mut *to, "large.jpg", &noise(5 << 20));
    end(to);
    let item = at(&root, "a.txt");
    let listed = p.stat(&item).expect("there");
    assert!(listed.attributes.contains(Attributes::ENCRYPTED));
    assert_eq!(kind(read(&p, &item)), ErrorKind::PasswordNeeded);
    let unlock = |word: &str| p.unlock(&item, &Password::new(word));
    assert_eq!(kind(unlock("secret")), ErrorKind::PasswordWrong);
    unlock("비밀 secret").expect("right");
    assert_eq!(read(&p, &item).expect("read"), b"text");
    assert_eq!(read(&p, &at(&root, "a.jpg")).expect("read"), b"picture");
    assert_eq!(read(&p, &at(&root, "none")).expect("read"), b"");
    let large = read(&p, &at(&root, "large.jpg")).expect("read");
    assert!(large == noise(5 << 20));
}

#[test]
fn a_7z_with_hidden_names_asks_before_it_lists() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    for (name, items) in [("a.7z", 1), ("only folders.7z", 0)] {
        let (mut to, root) = begin(work.path(), name, &how(locked(true)));
        dir(&mut *to, "secret folder");
        for _ in 0..items {
            file(&mut *to, "secret name.txt", b"text");
        }
        end(to);
        assert_eq!(kind(common::list(&p, &root)), ErrorKind::PasswordNeeded);
        let bytes = std::fs::read(work.path().join(name)).expect("there");
        let secret: Vec<u8> = "secret".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(!bytes.windows(secret.len()).any(|part| part == secret));
        p.unlock(&root, &Password::new("비밀 secret"))
            .expect("right");
        assert_eq!(tree(&p, &root).len(), items + 1);
        if items > 0 {
            let item = at(&root, "secret name.txt");
            assert_eq!(read(&p, &item).expect("read"), b"text");
        }
    }
}

/// The key is made as slowly as 7-Zip makes it, and no two blocks start alike.
#[test]
fn a_lock_is_as_strong_as_the_one_of_7_zip() {
    let work = tempfile::tempdir().expect("a folder");
    let (mut to, _) = begin(work.path(), "a.7z", &how(locked(false)));
    let same = noise(5 << 20);
    file(&mut *to, "1.jpg", &same);
    file(&mut *to, "2.jpg", &same);
    end(to);
    let file = std::fs::File::open(work.path().join("a.7z")).expect("there");
    let read = sevenz_rust2::Archive::read(&mut &file, &"비밀 secret".into()).expect("read");
    let locks: Vec<&[u8]> = read
        .blocks
        .iter()
        .flat_map(|block| &block.coders)
        .filter(|coder| coder.encoder_method_id() == [6, 0xf1, 7, 1])
        .map(sevenz_rust2::Coder::properties)
        .collect();
    assert_eq!(locks.len(), 2);
    assert_eq!(locks[0][0] & 0x3f, 19);
    assert_eq!(locks[0][..18], locks[1][..18]);
    assert_ne!(locks[0][18..], locks[1][18..]);
}

#[test]
fn a_file_that_fails_is_not_there() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let (mut to, root) = begin(work.path(), "a.7z", &how(Lock::None));
    let fail = |to: &mut dyn rf_vfs::Packing, left: usize| {
        let entry = entry("bad", EntryKind::File, left + 1);
        let failed = to.file(&path("bad"), &entry, None, &mut Breaks { left });
        let Err(PackError::Item(error)) = failed else {
            panic!("{failed:?}");
        };
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    };
    file(&mut *to, "first", b"first");
    fail(&mut *to, 1_000);
    fail(&mut *to, 6 << 20);
    file(&mut *to, "bad", b"again");
    let large = noise(5 << 20);
    file(&mut *to, "large", &large);
    fail(&mut *to, 6 << 20);
    end(to);
    assert_eq!(tree(&p, &root).len(), 3);
    assert_eq!(read(&p, &at(&root, "first")).expect("read"), b"first");
    assert_eq!(read(&p, &at(&root, "bad")).expect("read"), b"again");
    assert!(read(&p, &at(&root, "large")).expect("read") == large);
}

/// What was taken out at the end leaves nothing behind the archive.
#[test]
fn nothing_is_behind_the_list() {
    let work = tempfile::tempdir().expect("a folder");
    let (mut to, _) = begin(work.path(), "a.7z", &how(Lock::None));
    let entry = entry("bad.jpg", EntryKind::File, 9 << 20);
    let failed = to.file(
        &path("bad.jpg"),
        &entry,
        None,
        &mut Breaks { left: 8 << 20 },
    );
    assert!(matches!(failed, Err(PackError::Item(_))));
    end(to);
    let made = std::fs::metadata(work.path().join("a.7z")).expect("there");
    assert!(made.len() < 200, "{}", made.len());
}

/// A block of small files is packed while no byte is asked for.
#[test]
fn packing_stops_when_it_is_told_to() {
    let work = tempfile::tempdir().expect("a folder");
    let path_of = VPath::local(work.path().join("a.7z")).expect("a path");
    let into = LocalProvider::new().open_make(&path_of, MakeMode::New);
    let cancel = CancelToken::new();
    let mut to = provider(work.path())
        .pack(into.expect("made"), &how(Lock::None), &cancel)
        .expect("begun");
    file(&mut *to, "a", b"text");
    cancel.cancel();
    to.finish().expect_err("stopped");
}

/// In pieces, as `name.7z.001` and on: a list, a head and an item are over the borders.
#[test]
fn a_split_archive_reads_back() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let text = noise(100_000);
    for (format, lock) in [
        (PackFormat::Zip, Lock::None),
        (PackFormat::SevenZ, Lock::None),
        (PackFormat::SevenZ, locked(true)),
    ] {
        let how = PackHow {
            format,
            lock,
            ..PackHow::default()
        };
        let name = format!("{}-{}", how.lock.is_locked(), format.ending());
        let folder = VPath::local(work.path()).expect("a path");
        let first = VPath::archive(&folder.join(format!("{name}.7z.001")).expect("a name"));
        let open = {
            let (folder, name) = (folder.clone(), name.clone());
            move |number: usize, mode| {
                let piece = folder.join(format!("{name}.7z.{:03}", number + 1))?;
                LocalProvider::new().open_make(&piece, mode)
            }
        };
        let into = Box::new(rf_jobs::Pieces::new(Box::new(open), Some(7_000)));
        let mut to = p.pack(into, &how, &CancelToken::new()).expect("begun");
        for name in ["1.jpg", "2.txt"] {
            file(&mut *to, name, &text);
        }
        end(to);
        if how.lock.is_locked() {
            p.unlock(&first, &Password::new("비밀 secret"))
                .expect("right");
        }
        for name in ["1.jpg", "2.txt"] {
            assert!(
                read(&p, &at(&first, name)).expect("read") == text,
                "{format:?}"
            );
        }
    }
}
