//! The folders whose files are never sent, and whether a file is below one of them (AI-04).
//!
//! A folder has many names: a link or a junction leads to it, a drive letter stands for it, its name is
//! typed in other capitals or with split letters. So a file is looked at under the name it is asked for by
//! and under its real one, which has no link in it, and each folder above it also by its number in the file
//! system, which all its names have in common. What is in an archive is where the archive is.
//!
//! What cannot be told is no permission: [`Held::Unknown`] is left out as [`Held::Held`] is.

use std::cell::RefCell;
use std::collections::HashMap;
use std::iter::successors;

use rf_core::{ErrorKind, FileId, VPath, VolumeId};
use rf_platform::resolved_file_identity;
use rf_vfs::loosest_name;

/// Whether a file may be sent, as far as its folders say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// It is below a folder whose files are never sent.
    Held,
    /// It is below none.
    Free,
    /// Nobody can say. It is left out too.
    Unknown,
}

/// The folders whose files are never sent, as they are now. Everything here asks the disks, so it is a
/// worker's, and it is made anew for each errand.
#[derive(Debug)]
pub struct Never {
    folders: Vec<Folder>,
    /// One of them names no folder of this computer, or may be there and cannot be told. What the person
    /// meant with it nobody knows, so it could hold any file.
    is_unclear: bool,
    /// Whether a folder that was asked about is one of them, by its number. `None`: it has none.
    asked: RefCell<HashMap<VPath, Option<bool>>>,
}

#[derive(Debug)]
struct Folder {
    path: VPath,
    /// The names of `path`, and those of the folder without a link in them.
    names: Vec<Vec<String>>,
    identity: Option<(VolumeId, FileId)>,
    /// It has no number, and may be there all the same.
    is_unclear: bool,
}

/// Whether `text` names a folder of a disk, as far as a look at the text alone can tell: this reads nothing.
/// A folder in an archive does too.
pub fn names_a_folder(text: &str) -> bool {
    address(text).is_some()
}

fn address(text: &str) -> Option<VPath> {
    let path = VPath::parse(text).ok()?;
    path.outermost().as_local().is_some().then_some(path)
}

/// The names of `path` from the top, each so that any file system that takes two for one has one for them.
fn names(path: &VPath) -> Vec<String> {
    let parts = path
        .as_local()
        .into_iter()
        .flat_map(|path| path.components().map(|part| loosest_name(part.as_os_str())));
    parts.collect()
}

/// `path` without a link in it. `None` when it is not there, or the system does not say.
fn real(path: &VPath) -> Option<VPath> {
    let real = std::fs::canonicalize(path.to_extended_length()?).ok()?;
    VPath::local(real).ok()
}

/// Whether a folder may be there though the system said `error` and not which one it is. Then the files in
/// it may be reached by a name that is not known here: a share that does not answer under one name can be
/// connected under another.
fn may_be_there(error: ErrorKind) -> bool {
    !matches!(
        error,
        ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::Disconnected
    )
}

impl Folder {
    fn new(path: VPath) -> Folder {
        // In an archive nothing has a number: then all of the archive is held.
        let place = path.outermost();
        let identity = resolved_file_identity(&place);
        let is_unclear = identity
            .as_ref()
            .is_err_and(|error| may_be_there(error.kind()));
        Folder {
            names: [Some(place.clone()), real(&place)]
                .iter()
                .flatten()
                .map(names)
                .collect(),
            path,
            identity: identity.ok(),
            is_unclear,
        }
    }
}

impl Never {
    /// Looks at `folders`, each as [`VPath::parse`] reads it.
    pub fn new(folders: &[String]) -> Never {
        let known: Vec<Folder> = folders
            .iter()
            .filter_map(|folder| address(folder))
            .map(Folder::new)
            .collect();
        Never {
            is_unclear: known.len() < folders.len() || known.iter().any(|folder| folder.is_unclear),
            folders: known,
            asked: RefCell::default(),
        }
    }

    /// Whether `path` is one of the folders or in one of them.
    pub fn holds(&self, path: &VPath) -> Held {
        if self.folders.is_empty() && !self.is_unclear {
            return Held::Free;
        }
        let file = path.outermost();
        if self.holds_names(&file) {
            return Held::Held;
        }
        let Some(file) = real(&file) else {
            return Held::Unknown;
        };
        if self.holds_names(&file) {
            return Held::Held;
        }
        let mut is_sure = !self.is_unclear;
        for folder in successors(Some(file), VPath::parent) {
            match self.is_one(folder) {
                Some(true) => return Held::Held,
                Some(false) => {}
                None => is_sure = false,
            }
        }
        if is_sure { Held::Free } else { Held::Unknown }
    }

    /// The folders that cannot be found, as they were given: moved, renamed, or on a drive that is not
    /// connected. What was in one of them is held no more where it is now. Those that may be there and cannot
    /// be told are among them: as long as one is in the list, what it does not hold by name is
    /// [`Held::Unknown`].
    pub fn missing(&self) -> Vec<VPath> {
        let missing = self
            .folders
            .iter()
            .filter(|folder| folder.identity.is_none());
        missing.map(|folder| folder.path.clone()).collect()
    }

    fn holds_names(&self, path: &VPath) -> bool {
        let path = names(path);
        let mut all = self.folders.iter().flat_map(|folder| &folder.names);
        all.any(|folder| path.starts_with(folder))
    }

    /// Whether `folder` is one of the folders by its number. Each is asked about once.
    fn is_one(&self, folder: VPath) -> Option<bool> {
        if let Some(known) = self.asked.borrow().get(&folder) {
            return *known;
        }
        let identity = resolved_file_identity(&folder).ok();
        let is_one = identity.map(|identity| {
            let mut all = self.folders.iter();
            all.any(|folder| folder.identity == Some(identity))
        });
        self.asked.borrow_mut().insert(folder, is_one);
        is_one
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use rf_platform::links::{LinkKind, make_link};

    use super::*;

    /// A name, and the same as a Mac may write it: each letter in its parts.
    const WHOLE: &str = "학생 Ä";
    const SPLIT: &str = "\u{1112}\u{1161}\u{11A8}\u{1109}\u{1162}\u{11BC} A\u{308}";

    fn at(path: &Path) -> VPath {
        VPath::local(path).expect("a path")
    }

    /// A list of `folders`.
    fn never(folders: &[&Path]) -> Never {
        let folders: Vec<String> = folders.iter().map(|folder| at(folder).to_uri()).collect();
        Never::new(&folders)
    }

    /// Makes the file `names` below `root`, and the folders above it.
    fn file(root: &Path, names: &[&str]) -> PathBuf {
        let path = names
            .iter()
            .fold(root.to_owned(), |path, name| path.join(name));
        fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        fs::write(&path, b"x").expect("a file");
        path
    }

    /// Makes `link` lead to the folder `target`: a junction on Windows, which needs no right.
    fn link_folder(target: &Path, link: &Path) {
        let kind = if cfg!(windows) {
            LinkKind::Junction
        } else {
            LinkKind::Symlink
        };
        make_link(kind, target, link).expect("a link");
    }

    #[test]
    fn what_is_below_a_folder_never_sent_is_held() {
        let root = tempfile::tempdir().expect("a folder");
        let (root, pupils) = (root.path(), root.path().join("학생"));
        let near = file(root, &["학생", "a.txt"]);
        let far = file(root, &["학생", "1반", "b", "c.txt"]);
        let other = file(root, &["수업", "a.txt"]);
        let list = never(&[&pupils]);
        for path in [&near, &far, &pupils] {
            assert_eq!(list.holds(&at(path)), Held::Held);
        }
        assert_eq!(list.holds(&at(&other)), Held::Free);
        assert_eq!(list.holds(&at(root)), Held::Free, "it is above it");
        // Of a file that is gone by now its name says it still.
        fs::remove_file(&near).expect("removed");
        assert_eq!(list.holds(&at(&near)), Held::Held);
        // With a whole disk in the list nothing of it goes.
        let top = at(root);
        let top = successors(Some(top), VPath::parent).last().expect("a root");
        assert_eq!(Never::new(&[top.to_uri()]).holds(&at(&other)), Held::Held);
    }

    #[test]
    fn a_link_into_a_folder_never_sent_is_held() {
        let root = tempfile::tempdir().expect("a folder");
        let (root, pupils) = (root.path(), root.path().join("학생"));
        file(root, &["학생", "a.txt"]);
        file(root, &["학생", "1반", "b.txt"]);
        let to_it = root.join("link");
        let below_it = root.join("deeper");
        link_folder(&pupils, &to_it);
        link_folder(&pupils.join("1반"), &below_it);
        let list = never(&[&pupils]);
        for path in [
            to_it.join("a.txt"),
            below_it.join("b.txt"),
            below_it.clone(),
        ] {
            assert_eq!(list.holds(&at(&path)), Held::Held);
        }
        // The list can name the link, and the file be asked for by the other name.
        let list = never(&[&to_it]);
        for path in [pupils.join("a.txt"), below_it.join("b.txt")] {
            assert_eq!(list.holds(&at(&path)), Held::Held);
        }
        // A link that leads out of it has its own place in it: the name is what the person sees.
        let free = file(root, &["수업", "a.txt"]);
        let out = pupils.join("out");
        link_folder(free.parent().expect("a folder"), &out);
        let list = never(&[&pupils]);
        assert_eq!(list.holds(&at(&out.join("a.txt"))), Held::Held);
        assert_eq!(list.holds(&at(&free)), Held::Free);
    }

    /// Windows makes no link to a file without a right of its own.
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_file_in_a_folder_never_sent_is_held() {
        let root = tempfile::tempdir().expect("a folder");
        let root = root.path();
        let secret = file(root, &["학생", "a.txt"]);
        let link = root.join("b.txt");
        make_link(LinkKind::Symlink, &secret, &link).expect("a link");
        let list = never(&[&root.join("학생")]);
        assert_eq!(list.holds(&at(&link)), Held::Held);
        // One that leads nowhere says nothing.
        let nowhere = root.join("c.txt");
        make_link(LinkKind::Symlink, &root.join("gone"), &nowhere).expect("a link");
        assert_eq!(list.holds(&at(&nowhere)), Held::Unknown);
    }

    #[test]
    fn other_capitals_and_split_letters_are_held() {
        let root = tempfile::tempdir().expect("a folder");
        let root = root.path();
        let path = file(root, &["Pupils", WHOLE, "a.txt"]);
        for folder in [
            root.join("PUPILS"),
            root.join("pupils").join("학생 ä"),
            root.join("Pupils").join(SPLIT),
            root.join("PUPILS").join(SPLIT.to_lowercase()),
        ] {
            assert_eq!(never(&[&folder]).holds(&at(&path)), Held::Held);
        }
        // The other way round: the file is asked for by the odd name.
        let list = never(&[&root.join("Pupils").join(WHOLE)]);
        let odd = root.join("pupils").join(SPLIT).join("A.TXT");
        assert_eq!(list.holds(&at(&odd)), Held::Held);
    }

    #[test]
    fn an_archive_inside_is_held() {
        let root = tempfile::tempdir().expect("a folder");
        let root = root.path();
        let inner = |archive: &Path| {
            let inside = VPath::archive(&at(archive)).join("b.zip").expect("a name");
            VPath::archive(&inside).join("c.txt").expect("a name")
        };
        let held = file(root, &["학생", "a.zip"]);
        let free = file(root, &["수업", "a.zip"]);
        let list = never(&[&root.join("학생")]);
        assert_eq!(list.holds(&inner(&held)), Held::Held);
        assert_eq!(list.holds(&inner(&free)), Held::Free);
        // A folder in an archive holds all of the archive.
        let folder = VPath::archive(&at(&free)).join("반").expect("a name");
        let list = Never::new(&[folder.to_uri()]);
        assert_eq!(list.holds(&inner(&free)), Held::Held);
        assert_eq!(list.holds(&at(&free)), Held::Held);
        assert_eq!(list.holds(&inner(&held)), Held::Free);
    }

    #[test]
    fn a_neighbour_with_the_same_beginning_is_free() {
        let root = tempfile::tempdir().expect("a folder");
        let root = root.path();
        let list = never(&[&root.join("문서")]);
        let (held, free) = (
            file(root, &["문서", "a.txt"]),
            file(root, &["문서2", "a.txt"]),
        );
        assert_eq!(list.holds(&at(&held)), Held::Held);
        assert_eq!(list.holds(&at(&free)), Held::Free);
    }

    #[test]
    fn what_cannot_be_told_is_left_out() {
        let root = tempfile::tempdir().expect("a folder");
        let root = root.path();
        let here = at(&file(root, &["수업", "a.txt"]));
        let gone = at(&root.join("수업").join("gone.txt"));
        let nowhere = VPath::parse("shell://trash/a.txt").expect("an address");
        fs::create_dir(root.join("학생")).expect("a folder");
        let list = never(&[&root.join("학생")]);
        assert_eq!(list.holds(&here), Held::Free);
        for path in [&gone, &nowhere] {
            assert_eq!(list.holds(path), Held::Unknown);
        }
        // A folder that is none: nobody knows what was meant with it.
        for text in ["학생", "", "~/학생", "shell://thispc", "nothing://a"] {
            assert!(!names_a_folder(text), "{text}");
            let good = at(&root.join("학생")).to_uri();
            let list = Never::new(&[good, text.to_owned()]);
            assert_eq!(list.holds(&here), Held::Unknown, "{text}");
            let inside = at(&root.join("학생").join("a.txt"));
            assert_eq!(list.holds(&inside), Held::Held, "{text}");
        }
        // Without a folder in the list there is nothing to ask.
        for path in [&here, &gone, &nowhere] {
            assert_eq!(Never::new(&[]).holds(path), Held::Free);
        }
    }

    /// A share that does not answer, or a folder that the app may not ask about: it can have another name by
    /// which the files in it are reached, and nobody knows its number. Here the system follows a link that
    /// leads to itself, and gives up.
    #[cfg(unix)]
    #[test]
    fn a_folder_of_the_list_that_cannot_be_told_could_hold_any_file() {
        let root = tempfile::tempdir().expect("a folder");
        let root = root.path();
        let here = at(&file(root, &["수업", "a.txt"]));
        let (odd, fine) = (root.join("학생"), root.join("상담"));
        make_link(LinkKind::Symlink, &odd, &odd).expect("a link");
        let secret = at(&file(root, &["상담", "a.txt"]));
        let list = never(&[&odd, &fine]);
        assert_eq!(list.holds(&here), Held::Unknown);
        for path in [&secret, &at(&odd.join("a.txt"))] {
            assert_eq!(list.holds(path), Held::Held, "what is known stays so");
        }
        // The person learns which one it is.
        assert_eq!(list.missing(), [at(&odd)]);
        assert_eq!(never(&[&fine]).holds(&here), Held::Free);
    }

    /// The same by the kinds of errors, as the systems have them.
    #[test]
    fn only_a_folder_that_is_surely_not_there_holds_nothing() {
        use ErrorKind::{
            Busy, Disconnected, InvalidPath, NotADirectory, NotFound, Other, PermissionDenied,
            PrivacyDenied, TimedOut, Unsupported,
        };
        for kind in [NotFound, NotADirectory, Disconnected] {
            assert!(!may_be_there(kind), "{kind:?}");
        }
        for kind in [
            PermissionDenied,
            PrivacyDenied,
            TimedOut,
            Unsupported,
            InvalidPath,
            Busy,
            Other,
        ] {
            assert!(may_be_there(kind), "{kind:?}");
        }
    }

    #[test]
    fn a_folder_that_is_gone_is_missing() {
        let root = tempfile::tempdir().expect("a folder");
        let root = root.path();
        let (here, gone) = (root.join("학생"), root.join("gone").join("학생"));
        fs::create_dir(&here).expect("a folder");
        let other = at(&file(root, &["수업", "a.txt"]));
        let list = never(&[&here, &gone]);
        assert_eq!(list.missing(), [at(&gone)]);
        assert_eq!(list.holds(&other), Held::Free, "the other folders count");
        assert_eq!(list.holds(&at(&gone.join("a.txt"))), Held::Held);
        // In an archive that is there nothing can be looked for.
        let archive = file(root, &["a.zip"]);
        let folder = VPath::archive(&at(&archive)).join("반").expect("a name");
        let list = Never::new(&[folder.to_uri()]);
        assert_eq!(list.missing(), [] as [VPath; 0]);
        fs::remove_file(&archive).expect("removed");
        assert_eq!(Never::new(&[folder.to_uri()]).missing(), [folder]);
    }
}
