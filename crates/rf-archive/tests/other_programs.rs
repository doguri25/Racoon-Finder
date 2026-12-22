//! Archives this app makes and changes, read by 7-Zip where that is installed: what only this app
//! can read is no archive.

mod common;
mod make;

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

use common::{at, noise, provider};
use make::{adding, again, begin, dir, end, file, replace};
use rf_vfs::{Changes, Lock, PackFormat, PackHow, Password, Provider};
use unicode_normalization::UnicodeNormalization;

const WORD: &str = "a secret 1";

/// What 7-Zip unpacks from `archive`: the files, each with its bytes, and the folders, which have
/// none. `None` when there is no 7-Zip here. On macOS it takes the letters of a name apart, which are
/// put together here.
fn unpacked(archive: &Path) -> Option<BTreeMap<String, Option<Vec<u8>>>> {
    fn walk(dir: &Path, above: &str, found: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for entry in std::fs::read_dir(dir).expect("listed") {
            let path = entry.expect("listed").path();
            let name = path.file_name().and_then(|name| name.to_str());
            let name: String = name.expect("text").nfc().collect();
            let name = format!("{above}{name}");
            if path.is_dir() {
                walk(&path, &format!("{name}/"), found);
                found.insert(name, None);
            } else {
                let bytes = std::fs::read(&path).expect("read");
                found.insert(name, Some(bytes));
            }
        }
    }
    let to = tempfile::tempdir().expect("a folder");
    let mut into = std::ffi::OsString::from("-o");
    into.push(to.path());
    let run = Command::new("7z")
        .args(["x", "-y", "-bd", &format!("-p{WORD}")])
        .arg(into)
        .arg(archive)
        .output();
    let done = match run {
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        run => run.expect("7-Zip runs"),
    };
    let told = String::from_utf8_lossy(&done.stdout);
    assert!(done.status.success(), "{}: {told}", archive.display());
    let mut found = BTreeMap::new();
    walk(to.path(), "", &mut found);
    Some(found)
}

#[test]
fn seven_zip_reads_what_this_app_makes_and_changes() {
    let work = tempfile::tempdir().expect("a folder");
    let p = provider(work.path());
    let text = "한 줄의 글\n".repeat(5_000).into_bytes();
    let raw = noise(200_000);
    let locks = |names: bool| Lock::With {
        password: Password::new(WORD),
        names,
    };
    let hows = [
        (PackFormat::Zip, Lock::None),
        (PackFormat::Zip, locks(false)),
        (PackFormat::SevenZ, Lock::None),
        (PackFormat::SevenZ, locks(false)),
        (PackFormat::SevenZ, locks(true)),
    ];
    for (number, (format, lock)) in hows.into_iter().enumerate() {
        let is_locked = !matches!(lock, Lock::None);
        let how = PackHow {
            format,
            lock,
            ..PackHow::default()
        };
        let name = format!("{number}.{}", format.ending());
        let (mut to, root) = begin(work.path(), &name, &how);
        dir(&mut *to, "사진");
        dir(&mut *to, "사진/빈 폴더");
        file(&mut *to, "사진/여름.txt", &text);
        file(&mut *to, "raw", &raw);
        file(&mut *to, "empty", b"");
        file(&mut *to, "old", b"old");
        end(to);
        let mut there: BTreeMap<String, Option<Vec<u8>>> = [
            ("사진", None),
            ("사진/빈 폴더", None),
            ("사진/여름.txt", Some(text.clone())),
            ("raw", Some(raw.clone())),
            ("empty", Some(Vec::new())),
            ("old", Some(b"old".to_vec())),
        ]
        .map(|(name, bytes)| (name.to_owned(), bytes))
        .into();
        let Some(found) = unpacked(&work.path().join(&name)) else {
            eprintln!("there is no 7-Zip here");
            return;
        };
        assert!(found == there, "{name}: {:?}", found.keys());

        if is_locked {
            p.unlock(&root, &Password::new(WORD)).expect("right");
        }
        let changes = Changes {
            gone: vec![at(&root, "old")],
            renamed: vec![(at(&root, "raw"), at(&root, "사진/그대로"))],
            ..adding()
        };
        let mut to = again(&p, work.path(), &root, &changes).expect("begun");
        file(&mut *to, "new", &text);
        end(to);
        replace(&p, work.path(), &root);
        there.remove("old");
        let moved = there.remove("raw").expect("there");
        there.insert("사진/그대로".to_owned(), moved);
        there.insert("new".to_owned(), Some(text.clone()));
        let found = unpacked(&work.path().join(&name)).expect("it was there");
        assert!(found == there, "{name}: {:?}", found.keys());
    }
}
