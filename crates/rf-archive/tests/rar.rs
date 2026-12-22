//! RAR archives. Nothing free makes them, so the files are ones of libarchive's own tests, made by
//! RAR itself (`tests/data/README.md`). The sums are the ones 7-Zip lists.

mod common;

use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;

use common::{at, data, kind, list, noise, provider, put, read, take, tree};
use rf_archive::ArchiveProvider;
use rf_core::{Attributes, EntryKind, Error, ErrorKind, VPath};
use rf_vfs::{Password, Provider};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// Whether each of `items` is there with the size and the sum it has here.
fn check(p: &ArchiveProvider, root: &VPath, items: &[(&str, usize, u32)]) {
    for &(path, len, sum) in items {
        let bytes = read(p, &at(root, path)).expect("read");
        assert_eq!((bytes.len(), crc32fast::hash(&bytes)), (len, sum), "{path}");
        let entry = p.stat(&at(root, path)).expect("there");
        assert_eq!(entry.size, len as u64, "{path}");
    }
}

const NUMBERS: [(&str, usize, u32); 7] = [
    ("test.bin", 1200, 0x7cca_70cd),
    ("test1.bin", 4096, 0x7e13_b2c6),
    ("test2.bin", 4096, 0xf166_afcb),
    ("test3.bin", 4096, 0x9fb1_23d9),
    ("test4.bin", 4096, 0x10c4_3ed4),
    ("test5.bin", 4096, 0xb9d1_55f2),
    ("test6.bin", 4096, 0x36a4_48ff),
];
const PROGRAM: (&str, usize, u32) = ("elf-Linux-ARMv7-ls", 90808, 0x886f_91eb);
/// Two programs that are in eight volumes, below a deep folder.
const DEEP: &str = "home/antek/temp/build/unrar5/libarchive/bin";
const PROGRAMS: [(&str, usize, u32); 2] = [
    ("bsdcat_test", 144_608, 0x3527_7473),
    ("bsdtar_test", 365_672, 0xe596_65f8),
];

/// The four files that are in each of the locked ones of 2024.
fn check_letters(p: &ArchiveProvider, root: &VPath, name: &str) {
    assert_eq!(
        tree(p, root),
        ["a.txt", "b.txt", "c.txt", "d.txt"],
        "{name}"
    );
    for letter in ["a", "b", "c", "d"] {
        let path = at(root, &format!("{letter}.txt"));
        let text = format!("This is from {letter}.txt");
        assert_eq!(read(p, &path).expect("read"), text.as_bytes(), "{name}");
        let entry = p.stat(&path).expect("there");
        assert!(entry.attributes.contains(Attributes::ENCRYPTED), "{name}");
    }
}

#[test]
fn real_rars_of_each_version_read() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let root = take(dir.path(), "rar/rar_compress_best.rar");
    let page = |path| (path, 20_111, 0x5e05_a663);
    let expected = [
        page("LibarchiveAddingTest.html"),
        ("testdir/test.txt", 20, 0xbec8_a242),
        page("testdir/LibarchiveAddingTest.html"),
    ];
    check(&p, &root, &expected);
    let link = p.stat(&at(&root, "testlink")).expect("there");
    assert_eq!(link.kind, EntryKind::Symlink);
    let through = read(&p, &at(&root, "testlink")).expect("read");
    assert_eq!(crc32fast::hash(&through), 0x5e05_a663);
    assert!(tree(&p, &root).contains(&"testemptydir/".to_owned()));

    check(&p, &take(dir.path(), "rar/rar5_solid.rar"), &NUMBERS);

    let root = take(dir.path(), "rar/rar_unicode.rar");
    let kanji = at(&root, "表だよ/漢字長いファイル名long-filename-in-漢字.txt");
    assert_eq!(read(&p, &kanji).expect("read"), b"kanji");
    let link = at(&root, "表だよ/ファイル");
    assert_eq!(read(&p, &link).expect("read"), b"kanji");

    let root = take(dir.path(), "rar/rar5_fileattr.rar");
    let hidden = p.stat(&at(&root, "ro_hidden.txt")).expect("there");
    let both = Attributes::READONLY | Attributes::HIDDEN;
    assert!(hidden.attributes.contains(both));
}

#[test]
fn links_of_a_rar_lead_to_what_is_in_it() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let root = take(dir.path(), "rar/rar5_symlink.rar");
    let link = at(&root, "symlink.txt");
    let target = p.read_link(&link).expect("a link").target;
    assert_eq!(target, Path::new("file.txt"));
    assert_eq!(read(&p, &link).expect("read"), b"1234\n");
    let folder = p.stat_target(&at(&root, "dirlink")).expect("there");
    assert_eq!(folder.kind, EntryKind::Dir);
    // Two names of one file: the second has no bytes of its own.
    let root = take(dir.path(), "rar/rar5_hardlink.rar");
    let second = at(&root, "hardlink.txt");
    assert_eq!(p.stat(&second).expect("there").size, 5);
    assert_eq!(read(&p, &second).expect("read"), b"1234\n");
}

#[test]
fn a_locked_rar_asks_for_its_password() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let unlock = |root: &VPath, word: &str| p.unlock(root, &Password::new(word));
    for (name, lists) in [
        ("rar4_solid_encrypted", true),
        ("rar4_solid_encrypted_filenames", false),
        ("rar5_solid_encrypted", true),
        ("rar5_encrypted_filenames", false),
    ] {
        let root = take(dir.path(), &format!("rar/{name}.rar"));
        let first = if lists {
            kind(read(&p, &at(&root, "b.txt")))
        } else {
            kind(list(&p, &root))
        };
        assert_eq!(first, ErrorKind::PasswordNeeded, "{name}");
        let wrong = kind(unlock(&root, "other"));
        assert_eq!(wrong, ErrorKind::PasswordWrong, "{name}");
        unlock(&root, "password").expect("it is the one");
        check_letters(&p, &root, name);
    }
    for name in ["rar_encryption_data", "rar_encryption_header"] {
        let root = take(dir.path(), &format!("rar/{name}.rar"));
        assert_eq!(kind(unlock(&root, "password")), ErrorKind::PasswordWrong);
        unlock(&root, "12345678").expect("it is the one");
        let bar = read(&p, &at(&root, "bar.txt")).expect("read");
        assert_eq!(bar, b"data of bar.txt\n", "{name}");
    }
    // One item is locked, the other is not.
    let root = take(dir.path(), "rar/rar_encryption_partially.rar");
    let bar = read(&p, &at(&root, "bar.txt")).expect("read");
    assert_eq!(bar, b"data of bar.txt\n");
    let foo = at(&root, "foo.txt");
    assert_eq!(kind(read(&p, &foo)), ErrorKind::PasswordNeeded);
    unlock(&foo, "12345678").expect("it is the one");
    assert_eq!(read(&p, &foo).expect("read"), b"data of foo.txt\n");
}

/// Another archive in the place of one whose list was locked too. The password of the first is no
/// reason to refuse the one of the second, and stays for when the first comes back.
#[test]
fn a_locked_rar_in_the_place_of_another_opens_with_its_own_password() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let replace = |name: &str| {
        let bytes = std::fs::read(data(name)).expect("it comes with the tests");
        put(dir.path(), "backup.rar", &bytes)
    };
    let root = replace("rar/rar5_encrypted_filenames.rar");
    p.unlock(&root, &Password::new("password")).expect("right");
    replace("rar/rar_encryption_header.rar");
    assert_eq!(kind(list(&p, &root)), ErrorKind::PasswordWrong);
    let unlock = |word: &str| p.unlock(&root, &Password::new(word));
    assert_eq!(kind(unlock("neither")), ErrorKind::PasswordWrong);
    unlock("12345678").expect("right");
    assert_ne!(list(&p, &root).expect("listed"), []);
    replace("rar/rar5_encrypted_filenames.rar");
    assert_ne!(list(&p, &root).expect("listed"), []);
}

fn take_volumes(dir: &Path, name: &str, count: usize) -> Vec<VPath> {
    (1..=count)
        .map(|part| take(dir, &format!("rar/{name}.part{part:02}.rar")))
        .collect()
}

#[test]
fn a_rar_in_volumes_reads_across_them() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let volumes = take_volumes(dir.path(), "rar5_multiarchive", 8);
    // Whichever of them is opened, it is the whole.
    for root in [&volumes[0], &volumes[4]] {
        check(&p, &at(root, DEEP), &PROGRAMS);
    }
    let path = at(&volumes[0], DEEP).join("bsdtar_test").expect("a name");
    let whole = read(&p, &path).expect("read");
    let mut opened = p.open_read(&path).expect("open");
    for from in [300_000, 5, 100_000] {
        let mut ten = [0; 10];
        opened.seek(SeekFrom::Start(from as u64)).expect("sought");
        opened.read_exact(&mut ten).expect("read");
        assert_eq!(ten, whole[from..from + 10], "{from}");
    }

    let volumes = take_volumes(dir.path(), "rar5_multiarchive_solid", 4);
    for root in [&volumes[0], &volumes[3]] {
        check(&p, root, &NUMBERS);
        check(&p, root, &[PROGRAM]);
    }

    // The old names, of an old version that does not say in a file whether there is another.
    for name in ["old.rar", "old.r00", "old.r01"] {
        take(dir.path(), &format!("rar/{name}"));
    }
    for name in ["old.rar", "old.r01"] {
        let file = VPath::local(dir.path().join(name)).expect("a path");
        let root = VPath::archive(&file);
        assert_eq!(
            tree(&p, &root),
            ["docs/", "docs/first.txt", "noise.bin", "last.txt"]
        );
        assert!(read(&p, &at(&root, "noise.bin")).expect("read") == noise(2500));
        assert_eq!(read(&p, &at(&root, "last.txt")).expect("read"), b"the last");
    }
}

#[test]
fn volumes_in_another_archive_are_found_there() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for part in 1..=4 {
        let name = format!("rar5_multiarchive_solid.part{part:02}.rar");
        zip.start_file(format!("set/{name}"), SimpleFileOptions::default())
            .expect("started");
        let bytes = std::fs::read(data(&format!("rar/{name}"))).expect("it comes with the tests");
        zip.write_all(&bytes).expect("written");
    }
    let bytes = zip.finish().expect("a zip").into_inner();
    let outer = put(dir.path(), "outer.zip", &bytes);
    let first = at(&outer, "set/rar5_multiarchive_solid.part02.rar");
    check(&p, &VPath::archive(&first), &NUMBERS);
}

#[test]
fn a_missing_volume_is_said_by_name() {
    let dir = tempfile::tempdir().expect("a folder");
    let p = provider(dir.path());
    let volumes = take_volumes(dir.path(), "rar5_multiarchive_solid", 4);
    let file = |part: usize| volumes[part - 1].holder().expect("in a file");
    let missing = |root: &VPath| match list(&p, root) {
        Err(Error::Io { path, source, .. }) => {
            let error = Error::io("list", path.clone(), source);
            assert_eq!(error.kind(), ErrorKind::PartMissing);
            path
        }
        other => panic!("{other:?}"),
    };
    // An archive that is open notices that one is gone, and that it is back.
    check(&p, &volumes[0], &NUMBERS);
    let third = file(3).as_local().expect("local").to_path_buf();
    std::fs::rename(&third, dir.path().join("away")).expect("moved");
    assert_eq!(missing(&volumes[0]), file(3));
    std::fs::rename(dir.path().join("away"), &third).expect("moved");
    check(&p, &volumes[0], &NUMBERS);

    std::fs::remove_file(file(1).as_local().expect("local")).expect("removed");
    assert_eq!(missing(&volumes[1]), file(1));
}

/// The files of libarchive's tests that once made a reader fall over, and good ones with a byte
/// changed or their end cut off.
#[test]
fn bad_bytes_are_an_error_not_a_panic() {
    let dir = tempfile::tempdir().expect("a folder");
    let try_out = |bytes: &[u8]| {
        let p = provider(dir.path());
        let root = put(dir.path(), "bad.rar", bytes);
        let entries = list(&p, &root).unwrap_or_default();
        for entry in &entries {
            let path = root.join(&entry.name).expect("a name that can be");
            let _ = read(&p, &path);
            let _ = p.read_link(&path);
            let _ = list(&p, &path);
        }
        entries.len()
    };
    for entry in std::fs::read_dir(data("rar/bad")).expect("listed") {
        try_out(&std::fs::read(entry.expect("listed").path()).expect("read"));
    }
    for name in ["rar5_solid", "rar5_symlink", "rar_unicode", "old"] {
        let good = std::fs::read(data(&format!("rar/{name}.rar"))).expect("read");
        for len in (0..good.len()).step_by(5) {
            try_out(&good[..len]);
        }
        let mut bad = good.clone();
        for (at, &byte) in good.iter().enumerate() {
            bad[at] = byte ^ [0x01, 0x80, 0xff][at % 3];
            try_out(&bad);
            bad[at] = byte;
        }
    }
}
