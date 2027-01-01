//! What two addresses have in common that lead to one item of this system: `C:\Users` and `c:\users` do
//! on Windows, and so do the two forms of a letter with a mark on macOS ([`NameFolding::of`]). For what is
//! kept of an item, and has to be found again by the address that a job, a drop or another list gives.
//!
//! A disk may tell apart what its system usually does not (a folder of Windows that is set so): two of its
//! items that differ in case alone are one here.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::iter::successors;
use std::path::{Component, MAIN_SEPARATOR, Path};

use rf_core::{Os, VPath};
use rf_vfs::{NameFolding, name_text};

/// What `path` is found by.
pub(crate) fn path_key(path: &VPath) -> Cow<'_, str> {
    match text(path) {
        Some(text) => folded(text),
        // An address of another kind, or a path that is no text: it is written so that no two are the same.
        None => Cow::Owned(folded(&path.to_uri()).into_owned()),
    }
}

/// Whether `is` holds for the key of `path` or of one that it is in: the folders above it, and the files
/// of the archives.
pub(crate) fn any_holder(path: &VPath, mut is: impl FnMut(&str) -> bool) -> bool {
    match text(path) {
        Some(text) => cuts(&folded(text)).any(is),
        None => with_holders(path).any(|path| is(&path_key(&path))),
    }
}

/// The keys of `path` and of all that it is in.
pub(crate) fn keys_of_holders(path: &VPath) -> Vec<String> {
    match text(path) {
        Some(text) => cuts(&folded(text)).map(str::to_owned).collect(),
        None => with_holders(path)
            .map(|path| path_key(&path).into_owned())
            .collect(),
    }
}

/// `path` and all that it is in, the nearest first.
pub(crate) fn with_holders(path: &VPath) -> impl Iterator<Item = VPath> + use<> {
    successors(Some(path.clone()), |path| {
        path.parent().or_else(|| path.holder())
    })
}

/// What a folder is found by among others of one disk: its names as [`path_key`] has them, with a `/`
/// between two, and nothing for a root. All that is below it starts with its key and a `/`.
pub(crate) fn way_key(way: &Path) -> String {
    let mut key = String::with_capacity(way.as_os_str().len());
    for part in way.components() {
        let name = match part {
            Component::Normal(name) => name,
            Component::Prefix(prefix) => prefix.as_os_str(),
            Component::RootDir | Component::CurDir | Component::ParentDir => continue,
        };
        if !key.is_empty() {
            key.push('/');
        }
        if let Some(text) = name.to_str() {
            key.push_str(&folded(text));
        } else {
            // No name that is text has a NUL, so none has this key.
            key.push('\0');
            for byte in name.as_encoded_bytes() {
                key.extend(
                    [byte >> 4, byte & 15]
                        .map(|half| char::from(b"0123456789abcdef"[usize::from(half)])),
                );
            }
        }
    }
    key
}

fn text(path: &VPath) -> Option<&str> {
    path.as_local().and_then(Path::to_str)
}

fn folded(text: &str) -> Cow<'_, str> {
    let folding = NameFolding::of(Os::CURRENT);
    // Every spelling is a name of its own there.
    if !folding.ignores_case() && !folding.ignores_form() {
        return Cow::Borrowed(text);
    }
    let text = name_text(OsStr::new(text), folding);
    if folding.ignores_case() {
        Cow::Owned(text.to_lowercase())
    } else {
        // It is text already, so nothing of it was lost.
        text
    }
}

/// `key`, and what is left of it without its last name, its last two, and so on. A root is not among
/// them as it is written: nothing gives a drive another name.
fn cuts(key: &str) -> impl Iterator<Item = &str> {
    successors(Some(key), |key| {
        key.rfind(MAIN_SEPARATOR).map(|end| &key[..end])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(parts: &str) -> VPath {
        let path = parts
            .split('/')
            .fold(std::env::temp_dir(), |path, part| path.join(part));
        VPath::local(path).expect("a local path")
    }

    #[test]
    fn case_and_form_count_where_the_system_has_them_count() {
        let folding = NameFolding::of(Os::CURRENT);
        let same = |a: &str, b: &str| path_key(&at(a)) == path_key(&at(b));
        assert!(same("Ab/c", "Ab/c"));
        assert_eq!(same("Ab/C", "aB/c"), folding.ignores_case());
        assert_eq!(same("\u{ac00}", "\u{1100}\u{1161}"), folding.ignores_form());
        assert!(!same("a/b", "a"));
    }

    #[test]
    fn a_holder_is_each_folder_above_and_the_file_of_an_archive() {
        let file = at("a/b.zip");
        let inside = VPath::archive(&file).join("c").expect("a name");
        for path in [&file, &inside] {
            let keys = keys_of_holders(path);
            for holder in with_holders(path).filter(|holder| holder.parent().is_some()) {
                let key = path_key(&holder);
                assert!(keys.iter().any(|one| *one == key), "{key} in {keys:?}");
                assert!(any_holder(path, |one| one == key), "{key}");
            }
            let other = at("a/b");
            assert!(!any_holder(path, |one| one == path_key(&other)));
        }
        assert!(any_holder(&inside, |key| key == path_key(&at("a"))));
    }

    #[test]
    fn the_key_of_a_way_is_that_of_its_names() {
        let folding = NameFolding::of(Os::CURRENT);
        let way = Path::new("Ab").join("c d");
        assert_eq!(way_key(Path::new("")), "");
        assert_eq!(way_key(&way).split('/').count(), 2);
        assert_eq!(
            way_key(&way) == way_key(&Path::new("aB").join("C D")),
            folding.ignores_case()
        );
        // A root has no name of its own, or that of its drive alone, and what is below it has that first.
        let below = std::env::temp_dir();
        let root = below.ancestors().last().expect("a root");
        assert!(!way_key(root).contains('/'));
        assert!(way_key(&below).starts_with(&way_key(root)));
    }

    #[cfg(unix)]
    #[test]
    fn a_name_that_is_no_text_is_told_from_others() {
        use std::os::unix::ffi::OsStrExt as _;
        let way = |name: &[u8]| way_key(Path::new(OsStr::from_bytes(name)));
        assert_ne!(way(b"\xff"), way(b"\xfe"));
        assert!(way(b"a/\xff").starts_with("a/"));
        let named = |name: &[u8]| {
            VPath::local(
                at("a")
                    .as_local()
                    .expect("local")
                    .join(OsStr::from_bytes(name)),
            )
            .expect("a local path")
        };
        let (one, other) = (named(b"\xff"), named(b"\xfe"));
        assert_ne!(path_key(&one), path_key(&other));
        assert!(any_holder(&one, |key| key == path_key(&at("a"))));
        assert!(keys_of_holders(&one).contains(&path_key(&at("a")).into_owned()));
    }
}
