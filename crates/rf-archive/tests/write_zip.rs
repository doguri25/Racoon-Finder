//! Zips this app makes, read again by it.

mod common;
mod make;

use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime};

use common::{at, kind, list, noise, provider, read, tree};
use make::{Breaks, begin, dir, end, entry, file, path};
use rf_core::{Attributes, EntryKind, ErrorKind, VPath};
use rf_vfs::{
    CancelToken, LinkTarget, LocalProvider, Lock, MakeMode, PackError, PackHow, Password, Provider,
    Strength,
};

#[test]
fn a_zip_holds_what_was_put_in() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let (mut to, root) = begin(work.path(), "a.zip", &PackHow::default());
    dir(&mut *to, "사진");
    dir(&mut *to, "사진/빈 폴더");
    file(&mut *to, "사진/여름.txt", b"summer");
    let run = entry("run.sh", EntryKind::File, 5);
    to.file(&path("run.sh"), &run, Some(0o755), &mut &b"#!/sh"[..])
        .expect("written");
    let link = entry("link", EntryKind::Symlink, 0);
    let target = LinkTarget {
        target: "사진/여름.txt".into(),
        is_dir: false,
    };
    to.link(&path("link"), &link, &target).expect("written");
    end(to);

    assert_eq!(
        tree(&p, &root),
        ["사진/", "사진/빈 폴더/", "사진/여름.txt", "run.sh", "link"]
    );
    assert_eq!(
        read(&p, &at(&root, "사진/여름.txt")).expect("read"),
        b"summer"
    );
    assert_eq!(read(&p, &at(&root, "link")).expect("read"), b"summer");
    let link = p.read_link(&at(&root, "link")).expect("a link");
    assert_eq!(link.target, Path::new("사진/여름.txt"));
    for name in ["사진", "사진/여름.txt", "run.sh", "link"] {
        let there = p.stat(&at(&root, name)).expect("there");
        assert_eq!(there.modified, run.modified, "{name}");
    }
    let mode = |name: &str| p.extras(&at(&root, name)).mode;
    assert_eq!(mode("run.sh"), Some(0o755));
    assert_eq!(mode("사진/여름.txt"), Some(0o644));
}

/// The seconds a zip has beside the old time end in January 2038.
#[test]
fn a_time_after_2038_is_not_one_before_1970() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let (mut to, root) = begin(work.path(), "a.zip", &PackHow::default());
    let times = [i32::MAX.unsigned_abs().into(), 2_147_483_648, 4_000_000_000];
    for seconds in times {
        let mut entry = entry("a", EntryKind::File, 1);
        entry.modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds));
        to.file(&path(&seconds.to_string()), &entry, None, &mut &b"1"[..])
            .expect("written");
    }
    end(to);
    for seconds in times {
        let there = p.stat(&at(&root, &seconds.to_string())).expect("there");
        let modified = there.modified.expect("a time");
        let since = modified.duration_since(SystemTime::UNIX_EPOCH);
        let off = since.expect("after 1970").as_secs().abs_diff(seconds);
        // The old time is that of a clock on the wall, in steps of two seconds.
        assert!(off <= 24 * 3600, "{seconds}: {off}");
    }
}

/// macOS gives the letters of a name in pieces.
#[test]
fn names_are_written_composed_and_flagged() {
    let work = tempfile::tempdir().expect("a folder");
    let (mut to, _) = begin(work.path(), "a.zip", &PackHow::default());
    file(
        &mut *to,
        "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}",
        b"x",
    );
    end(to);
    let bytes = std::fs::read(work.path().join("a.zip")).expect("there");
    let listed = bytes
        .windows(4)
        .position(|four| four == b"PK\x01\x02")
        .expect("a list");
    let flags = u16::from_le_bytes([bytes[listed + 8], bytes[listed + 9]]);
    assert_eq!(flags & (1 << 11), 1 << 11);
    assert!(bytes[listed + 46..].starts_with("한글".as_bytes()));
}

#[test]
fn each_strength_reads_back() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let text = b"the quick brown fox ".repeat(10_000);
    let mut sizes = Vec::new();
    for strength in [
        Strength::Store,
        Strength::Fast,
        Strength::Normal,
        Strength::Best,
    ] {
        let how = PackHow {
            strength,
            ..PackHow::default()
        };
        let name = format!("{strength:?}.zip");
        let (mut to, root) = begin(work.path(), &name, &how);
        file(&mut *to, "a.txt", &text);
        end(to);
        assert!(read(&p, &at(&root, "a.txt")).expect("read") == text);
        let made = std::fs::metadata(work.path().join(name)).expect("there");
        sizes.push(made.len());
    }
    assert!(sizes[0] > 200_000 && sizes[1] < 10_000, "{sizes:?}");
    assert!(sizes[1] >= sizes[2] && sizes[2] >= sizes[3], "{sizes:?}");
}

#[test]
fn a_packed_picture_is_only_stored() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let zeros = [0; 10_000];
    for (name, stored) in [("a.JPG", true), ("a.bmp", false), ("jpg", false)] {
        let (mut to, root) = begin(work.path(), &format!("{name}.zip"), &PackHow::default());
        file(&mut *to, name, &zeros);
        end(to);
        let size = p.packed_size(&root).expect("known");
        assert_eq!(size > 10_000, stored, "{name}");
        assert!(read(&p, &at(&root, name)).expect("read") == zeros);
    }
}

#[test]
fn a_locked_zip_opens_with_its_password_alone() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let how = PackHow {
        lock: Lock::With {
            password: Password::new("비밀 secret"),
            names: false,
        },
        ..PackHow::default()
    };
    let (mut to, root) = begin(work.path(), "a.zip", &how);
    dir(&mut *to, "d");
    file(&mut *to, "d/a.txt", b"text");
    file(&mut *to, "none", b"");
    end(to);
    let item = at(&root, "d/a.txt");
    let listed = p.stat(&item).expect("there");
    assert!(listed.attributes.contains(Attributes::ENCRYPTED));
    assert_eq!(kind(read(&p, &item)), ErrorKind::PasswordNeeded);
    let unlock = |word: &str| p.unlock(&item, &Password::new(word));
    assert_eq!(kind(unlock("secret")), ErrorKind::PasswordWrong);
    unlock("비밀 secret").expect("right");
    assert_eq!(read(&p, &item).expect("read"), b"text");
    assert_eq!(read(&p, &at(&root, "none")).expect("read"), b"");
    // AES-256: the third strength of the field that says so.
    let bytes = std::fs::read(work.path().join("a.zip")).expect("there");
    assert!(
        bytes
            .windows(9)
            .any(|field| { field.starts_with(&[0x01, 0x99, 7, 0]) && field.ends_with(b"AE\x03") })
    );
}

/// A lock whose password is lost makes no archive at all.
#[test]
fn an_archive_is_never_made_open_for_a_lost_password() {
    let work = tempfile::tempdir().expect("a folder");
    let how = PackHow {
        lock: Lock::Forgotten,
        ..PackHow::default()
    };
    let file = VPath::local(work.path().join("a.zip")).expect("a path");
    let into = LocalProvider::new().open_make(&file, MakeMode::New);
    let begun = provider(work.path()).pack(into.expect("made"), &how, &CancelToken::new());
    let error = begun.map(drop).expect_err("refused");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
}

#[test]
fn a_file_that_fails_midway_is_not_there() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    for (name, lock) in [
        ("open.zip", Lock::None),
        (
            "locked.zip",
            Lock::With {
                password: Password::new("a"),
                names: false,
            },
        ),
    ] {
        let how = PackHow {
            lock,
            ..PackHow::default()
        };
        let (mut to, root) = begin(work.path(), name, &how);
        file(&mut *to, "first", b"first");
        let entry = entry("bad", EntryKind::File, 1 << 20);
        let mut from = Breaks { left: 700_000 };
        let failed = to.file(&path("bad"), &entry, None, &mut from);
        let Err(PackError::Item(error)) = failed else {
            panic!("{failed:?}");
        };
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        // Its name is free for another try.
        file(&mut *to, "bad", b"again");
        file(&mut *to, "last", &noise(1_000));
        let failed = to.file(&path("end"), &entry, None, &mut Breaks { left: 700_000 });
        assert!(matches!(failed, Err(PackError::Item(_))));
        end(to);
        assert_eq!(tree(&p, &root), ["first", "bad", "last"]);
        if how.lock.is_locked() {
            p.unlock(&root, &Password::new("a")).expect("right");
        }
        assert_eq!(read(&p, &at(&root, "first")).expect("read"), b"first");
        assert_eq!(read(&p, &at(&root, "bad")).expect("read"), b"again");
        assert!(read(&p, &at(&root, "last")).expect("read") == noise(1_000));
        // What was taken out takes no room.
        let made = std::fs::metadata(work.path().join(name)).expect("there");
        assert!(made.len() < 3_000, "{}", made.len());
    }
}

/// The size is what was said when the folder was listed.
#[test]
fn a_file_that_grew_is_whole() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let (mut to, root) = begin(work.path(), "a.zip", &PackHow::default());
    for (name, said) in [("grew", 10), ("shrank", 900_000)] {
        let entry = entry(name, EntryKind::File, said);
        to.file(&path(name), &entry, None, &mut &noise(300_000)[..])
            .expect("written");
    }
    end(to);
    for name in ["grew", "shrank"] {
        assert_eq!(p.stat(&at(&root, name)).expect("there").size, 300_000);
        assert!(read(&p, &at(&root, name)).expect("read") == noise(300_000));
    }
}

/// More items than the short count can say.
#[test]
fn many_items_need_zip64() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let (mut to, root) = begin(work.path(), "a.zip", &PackHow::default());
    for n in 0..70_000 {
        file(&mut *to, &n.to_string(), b"");
    }
    end(to);
    assert_eq!(list(&p, &root).expect("listed").len(), 70_000);
}

#[test]
fn a_name_too_long_is_refused_alone() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let (mut to, root) = begin(work.path(), "a.zip", &PackHow::default());
    file(&mut *to, "first", b"first");
    let long = vec!["long".repeat(50); 400];
    for entry in [
        entry("long", EntryKind::File, 1),
        entry("long", EntryKind::Dir, 0),
    ] {
        let refused = if entry.kind == EntryKind::Dir {
            to.dir(&long, &entry)
        } else {
            to.file(&long, &entry, None, &mut &b"x"[..])
        };
        assert!(matches!(refused, Err(PackError::Item(_))), "{refused:?}");
    }
    file(&mut *to, "last", b"last");
    end(to);
    assert_eq!(tree(&p, &root), ["first", "last"]);
    assert_eq!(read(&p, &at(&root, "last")).expect("read"), b"last");
}
