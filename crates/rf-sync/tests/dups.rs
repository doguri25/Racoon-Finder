//! Files that are alike, and which of them go (DUP-01, DUP-02).

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use common::at;
use common::odd::Odd;
use proptest::prelude::*;
use rf_core::{ErrorKind, Scheme, VPath};
use rf_sync::dups::{Ask, By, Dups, File, Group, Keep, Missed, Refused, Stage, find, pick};
use rf_vfs::{CancelToken, Vfs};
use tempfile::TempDir;

/// The name of a report whole, and with its letters in their parts as macOS writes it.
const WHOLE: &str = "\u{bcf4}\u{ace0}\u{c11c}";
const SPLIT: &str = "\u{1107}\u{1169}\u{1100}\u{1169}\u{1109}\u{1165}";

/// No groups.
const NONE: [Vec<String>; 0] = [];

/// Whether the lists of a disk tell the numbers of its files: those of Windows never do, whatever the
/// disk, and those of [`Odd::no_numbers`] nowhere.
fn lists_tell_numbers(no_numbers: bool) -> bool {
    cfg!(unix) && !no_numbers
}

/// A folder for a test, and what is asked of it: at first for what is alike in all of it.
struct Place {
    _root: TempDir,
    /// The path of it, without the links that lead to where macOS has its temporary folders.
    base: PathBuf,
    ask: Ask,
    vfs: Vfs,
}

impl Place {
    fn new() -> Place {
        let root = tempfile::tempdir().unwrap();
        let folder = VPath::local(root.path().canonicalize().unwrap()).unwrap();
        Place {
            _root: root,
            base: folder.as_local().unwrap().to_owned(),
            ask: Ask {
                folders: vec![folder],
                by: By::Content,
                least: 1,
                never: Vec::new(),
                system: Vec::new(),
                everything: false,
            },
            vfs: Vfs::with_local(),
        }
    }

    fn on(disk: Odd) -> (Place, Arc<Odd>) {
        let mut place = Place::new();
        let disk = Arc::new(disk);
        place.vfs.register(disk.clone());
        (place, disk)
    }

    fn native(&self, path: &str) -> PathBuf {
        self.base.join(path.split('/').collect::<PathBuf>())
    }

    fn path(&self, path: &str) -> VPath {
        VPath::local(self.native(path)).unwrap()
    }

    fn paths(&self, paths: &[&str]) -> Vec<VPath> {
        paths.iter().map(|path| self.path(path)).collect()
    }

    /// A file; the folders on the way are made.
    fn put(&self, path: &str, text: impl AsRef<[u8]>) -> &Place {
        let path = self.native(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        self
    }

    /// Another name for the file `first`.
    fn link(&self, first: &str, path: &str) -> &Place {
        let path = self.native(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::hard_link(self.native(first), path).unwrap();
        self
    }

    fn try_find(&self) -> Result<Dups, Refused> {
        find(&self.ask, &self.vfs, &CancelToken::new(), &|_| {})
    }

    fn found(&self) -> Dups {
        self.try_find().unwrap()
    }

    /// The groups, each with the paths of its files below the folder of the test and how many other names
    /// each has.
    fn groups(&self) -> Vec<Vec<String>> {
        self.shown(&self.found())
    }

    fn shown(&self, found: &Dups) -> Vec<Vec<String>> {
        let file = |file: &File| {
            let path = file.path.as_local().unwrap();
            let below = path.strip_prefix(&self.base).unwrap();
            let names: Vec<_> = below.iter().map(|name| name.to_str().unwrap()).collect();
            let more = match file.other_names {
                0 => String::new(),
                more => format!(" +{more}"),
            };
            names.join("/") + &more
        };
        let groups = found.groups.iter();
        groups
            .map(|group| group.files.iter().map(file).collect())
            .collect()
    }
}

/// A file of more than the first bytes that are read of each, which ends with `end`.
fn long(end: &str) -> String {
    "0123456789abcdef".repeat(5000) + end
}

#[test]
fn files_of_the_same_bytes_are_a_group() {
    let place = Place::new();
    place
        .put("one", "abc")
        .put("a/two", "abc")
        .put("a/b/three", "abc")
        .put("of one size", "abd")
        .put("longer", "abcd");
    let found = place.found();
    assert_eq!(place.shown(&found), [["a/b/three", "a/two", "one"]]);
    assert_eq!(found.groups[0].spare(), 6);
    assert_eq!((found.files, found.missed), (5, Missed::default()));
    let one = &found.groups[0].files[2];
    let meta = fs::metadata(place.native("one")).unwrap();
    assert_eq!((one.size, one.modified), (3, meta.modified().ok()));
    assert!(one.identity.is_some());
}

#[test]
fn files_that_only_begin_alike_are_not() {
    let place = Place::new();
    let head = "x".repeat(64 << 10);
    place
        .put("one", long("a"))
        .put("other", long("b"))
        .put("just the first bytes", &head)
        .put("and one more", head.clone() + "x");
    assert_eq!(place.groups(), NONE);
    place.put("again", long("b")).put("that long too", &head);
    assert_eq!(
        place.groups(),
        [
            ["again", "other"],
            ["just the first bytes", "that long too"]
        ]
    );
}

#[test]
fn names_are_alike_whatever_their_case_and_the_form_of_their_letters() {
    let mut place = Place::new();
    place
        .put(&format!("a/{WHOLE}.TXT"), "four")
        .put(&format!("b/{SPLIT}.txt"), "seven")
        .put("a/size.txt", "one")
        .put("b/Size.txt", "two")
        .put("b/other.txt", "two");
    place.ask.by = By::NameAndSize;
    let sizes = vec!["a/size.txt".to_owned(), "b/Size.txt".to_owned()];
    assert_eq!(place.groups(), std::slice::from_ref(&sizes));
    place.ask.by = By::Name;
    let reports = vec![format!("a/{WHOLE}.TXT"), format!("b/{SPLIT}.txt")];
    assert_eq!(place.groups(), [reports, sizes]);
    assert_eq!(place.found().groups[0].spare(), 4);
}

/// All that is not text would be one name when it is shown.
#[test]
#[cfg(target_os = "linux")]
fn names_that_are_no_text_are_alike_only_when_they_are_the_same() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let mut place = Place::new();
    place.put("a/x", "").put("b/x", "");
    for (folder, name) in [
        ("a", b"\xff"),
        ("b", b"\xfe"),
        ("a", b"\xfd"),
        ("b", b"\xfd"),
    ] {
        let folder = place.native(folder);
        fs::write(folder.join(OsStr::from_bytes(name)), "x").unwrap();
    }
    place.ask.by = By::Name;
    let found = place.found();
    assert_eq!(found.groups.len(), 1);
    let name = found.groups[0].files[0].path.file_name().unwrap();
    assert_eq!(name.as_bytes(), b"\xfd");
}

#[test]
fn small_files_are_left_out() {
    let mut place = Place::new();
    place
        .put("empty", "")
        .put("empty too", "")
        .put("two", "ab")
        .put("two too", "ab");
    for (least, groups, files) in [(0, 2, 4), (1, 1, 2), (2, 1, 2), (3, 0, 0)] {
        place.ask.least = least;
        let found = place.found();
        assert_eq!((found.groups.len(), found.files), (groups, files));
    }
}

#[test]
fn the_names_of_one_file_are_one() {
    for by in [By::Content, By::NameAndSize, By::Name] {
        for no_numbers in [false, true] {
            let (mut place, _) = Place::on(Odd {
                no_numbers,
                ..Odd::default()
            });
            place.ask.by = by;
            for text in ["abc".to_owned(), long("a")] {
                place.put("b/it", &text).link("b/it", "a/it");
                assert_eq!(place.groups(), NONE, "{by:?}");
                place.link("b/it", "c/it").put("d/it", &text);
                assert_eq!(place.groups(), [["a/it +2", "d/it"]], "{by:?}");
                for folder in ["a", "b", "c", "d"] {
                    fs::remove_dir_all(place.native(folder)).unwrap();
                }
            }
        }
    }
}

#[test]
fn a_folder_that_is_asked_for_twice_is_read_once() {
    let mut place = Place::new();
    place.put("a/b/one", "abc").put("a/two", "abc");
    for folders in [["a", "a"].as_slice(), &["a", "a/b"], &["", "a/b", "a"]] {
        place.ask.folders = place.paths(folders);
        let found = place.found();
        assert_eq!(place.shown(&found), [["a/b/one", "a/two"]]);
        assert_eq!(found.files, 2);
    }
    // What is in the one that comes first comes first.
    place.put("a/a", "abc");
    place.ask.folders = place.paths(&["a/b", "a"]);
    assert_eq!(place.groups(), [["a/b/one", "a/a", "a/two"]]);
}

#[test]
#[cfg(unix)]
fn a_link_to_a_folder_that_is_asked_for_too_is_the_same_folder() {
    let mut place = Place::new();
    place.put("a/one", "abc").put("a/b/two", "abc");
    std::os::unix::fs::symlink("a", place.native("link")).unwrap();
    std::os::unix::fs::symlink("a/b", place.native("deeper")).unwrap();
    for (folders, files, found_in) in [
        (["a", "link"], ["a/b/two", "a/one"], ["a", "a"]),
        (["link", "a"], ["link/b/two", "link/one"], ["link", "link"]),
        (["deeper", "a"], ["a/b/two", "a/one"], ["a/b", "a"]),
    ] {
        place.ask.folders = place.paths(&folders);
        let found = place.found();
        assert_eq!(place.shown(&found), [files]);
        assert_eq!(found.folders, place.paths(&found_in));
    }
}

#[test]
#[cfg(unix)]
fn links_are_no_files_and_are_not_followed() {
    use std::os::unix::fs::symlink;
    let place = Place::new();
    place.put("a/one", "abc");
    symlink("a/one", place.native("link")).unwrap();
    symlink("a", place.native("folder")).unwrap();
    symlink(".", place.native("a/round")).unwrap();
    let found = place.found();
    assert_eq!(place.shown(&found), NONE);
    assert_eq!((found.files, found.missed), (1, Missed::default()));
}

/// A folder that is mounted at a second place has no link in its path, and the files in it have the same
/// numbers.
#[test]
fn a_folder_that_is_reached_by_two_ways_has_each_file_once() {
    for no_numbers in [false, true] {
        for by in [By::Content, By::NameAndSize] {
            let (mut place, _) = Place::on(Odd {
                again: Some(("mounted", "first")),
                no_numbers,
                ..Odd::default()
            });
            place.ask.by = by;
            place
                .put("first/it", "abc")
                .put("first/in/it", "abc")
                .put("mounted/empty", "");
            let both = vec!["first/in/it +1".to_owned(), "first/it +1".to_owned()];
            assert_eq!(place.groups(), [both]);
            fs::remove_file(place.native("first/in/it")).unwrap();
            assert_eq!(place.groups(), NONE);
            // Both are asked for: the number of the folder tells that they are one.
            place.ask.folders = place.paths(&["mounted", "first"]);
            let found = place.found();
            assert_eq!((found.groups.len(), found.files), (0, 1));
            // Come upon on the way to it, it is not read again.
            place.ask.folders = place.paths(&["", "first"]);
            let files = place.found().files;
            assert!(no_numbers || files == 1);
        }
    }
}

/// One path must never be in a group twice, whatever the numbers say.
#[test]
fn a_folder_is_known_again_when_its_number_is_another_one() {
    let (mut place, _) = Place::on(Odd {
        new_numbers: Some(AtomicU64::new(0)),
        ..Odd::default()
    });
    place
        .put("a/b/it", "abc")
        .put("a/other", "abd")
        .put("a/Bin/it", "abc");
    place.ask.never = place.paths(&["a/Bin"]);
    for by in [By::Content, By::NameAndSize] {
        place.ask.by = by;
        for folders in [["a", "a/b"], ["a/b", "a"], ["a/b", "a/b"]] {
            place.ask.folders = place.paths(&folders);
            assert_eq!(place.groups(), NONE, "{by:?} {folders:?}");
        }
    }
    place.ask.folders = place.paths(&["a/Bin"]);
    assert!(matches!(place.try_find(), Err(Refused::Trash(_))));
}

/// Two mounts of one share are two volumes to Linux and macOS, and so may be a folder of this computer
/// and the share it is.
#[test]
fn a_share_that_is_mounted_twice_has_each_file_once() {
    for (on_a_server, groups) in [
        (["first", "mounted"].as_slice(), 0),
        (&["mounted"], 0),
        // Beside a disk that was copied number by number the same tells of two files.
        (&[], 1),
    ] {
        let (mut place, _) = Place::on(Odd {
            again: Some(("mounted", "first")),
            other_volumes: &["mounted"],
            on_a_server,
            ..Odd::default()
        });
        place.put("first/it", "abc").put("mounted/empty", "");
        place.ask.folders = place.paths(&["first", "mounted"]);
        for by in [By::Content, By::NameAndSize, By::Name] {
            place.ask.by = by;
            assert_eq!(place.found().groups.len(), groups, "{by:?} {on_a_server:?}");
        }
        place.put("first/other", "abc");
        place.ask.by = By::Content;
        let once = [["first/it +1", "first/other +1"]];
        if groups == 0 {
            assert_eq!(place.groups(), once);
        }
    }
}

/// Servers that give their files small numbers have the same ones for others, and so has a disk that was
/// copied to another as it is, and changed since.
#[test]
fn two_files_of_one_number_are_not_shown_as_alike() {
    let texts = [String::new(), long("")];
    for (text, no_numbers) in texts.iter().flat_map(|it| [(it, false), (it, true)]) {
        let (one, other) = (format!("{text}abc"), format!("{text}abd"));
        // A number that no list tells is asked for as the first bytes are read, and those may differ.
        let first_bytes_tell = text.is_empty() && !lists_tell_numbers(no_numbers);
        for other_volumes in [[].as_slice(), &["second"]] {
            let (mut place, _) = Place::on(Odd {
                one_number: &["one", "other"],
                on_a_server: &["first", "second"],
                other_volumes,
                no_numbers,
                ..Odd::default()
            });
            place
                .put("first/one", &one)
                .put("first/copy", &one)
                .put("second/other", &other)
                .put("second/like it", &other);
            place.ask.folders = place.paths(&["second", "first"]);
            let others = vec!["second/like it".to_owned(), "second/other".to_owned()];
            let ones = vec!["first/copy".to_owned(), "first/one".to_owned()];
            let found = place.groups();
            if other_volumes.is_empty() && !first_bytes_tell {
                // One of the two was not looked at.
                assert_eq!(found, [["second/like it", "second/other +1"]]);
            } else {
                assert_eq!(found, [others, ones]);
            }
        }
    }
}

/// A disk and its copy have the same numbers for their files, and a server that is searched too tells
/// nothing of them.
#[test]
fn a_folder_on_a_server_hides_nothing_of_two_disks() {
    for folders in [["first", "copy"].as_slice(), &["first", "copy", "nas"]] {
        let (mut place, _) = Place::on(Odd {
            again: Some(("copy", "first")),
            other_volumes: &["copy"],
            on_a_server: &["nas"],
            ..Odd::default()
        });
        place
            .put("first/it", "abc")
            .put("copy/empty", "")
            .put("nas/other", "zz");
        place.ask.folders = place.paths(folders);
        for by in [By::Content, By::NameAndSize, By::Name] {
            place.ask.by = by;
            assert_eq!(
                place.groups(),
                [["first/it", "copy/it"]],
                "{by:?} {folders:?}"
            );
        }
    }
}

/// Which of the two disks the server has is not known, and so only one of them is its.
#[test]
fn a_share_of_one_of_two_disks_hides_nothing_of_the_other() {
    let (mut place, _) = Place::on(Odd {
        one_number: &["it"],
        other_volumes: &["copy", "nas"],
        on_a_server: &["nas"],
        ..Odd::default()
    });
    for folder in ["first", "copy", "nas"] {
        place.put(&format!("{folder}/it"), "abc");
    }
    place.ask.folders = place.paths(&["first", "copy", "nas"]);
    for by in [By::Content, By::NameAndSize, By::Name] {
        place.ask.by = by;
        assert_eq!(place.groups(), [["first/it +1", "copy/it"]], "{by:?}");
    }
}

/// macOS takes the number of a file on a FAT disk from where its content is, and an empty one has none.
#[test]
fn empty_files_of_one_number_are_a_group() {
    for (fs_name, groups) in [
        (Some("msdos"), 1),
        (Some("exfat"), 1),
        // Elsewhere the same number is the same file.
        (Some("apfs"), 0),
        (None, 0),
    ] {
        let (mut place, _) = Place::on(Odd {
            one_number: &["one", "two"],
            fs_name,
            ..Odd::default()
        });
        place.put("one", "").put("two", "");
        place.ask.least = 0;
        assert_eq!(place.found().groups.len(), groups, "{fs_name:?}");
        // One with content is where no other is.
        place.put("one", "abc").put("two", "abc");
        assert_eq!(place.groups(), NONE, "{fs_name:?}");
    }
}

/// What a disk says of a file that is another thing by the time somebody acts on it is of no use to them.
#[test]
fn numbers_that_do_not_last_are_not_told() {
    for passing in [false, true] {
        let (place, _) = Place::on(Odd {
            new_numbers: passing.then(|| AtomicU64::new(0)),
            ..Odd::default()
        });
        place.put("one", "abc").put("two", "abc");
        let found = place.found();
        let told = |file: &File| file.identity.is_some();
        assert_eq!(
            found.groups[0].files.iter().filter(|it| told(it)).count(),
            if passing { 0 } else { 2 }
        );
    }
}

/// A list of Windows tells no volume: a drive that is mounted in a folder counts as a link there.
#[test]
#[cfg(unix)]
fn another_drive_is_not_gone_into_and_counted() {
    let (mut place, _) = Place::on(Odd {
        other_volumes: &["drive"],
        ..Odd::default()
    });
    place
        .put("a/it", "abc")
        .put("drive/it", "abc")
        .put("drive/in/it", "abc");
    let found = place.found();
    assert_eq!(place.shown(&found), NONE);
    let drive = (place.path("drive"), ErrorKind::CrossesDevices);
    assert_eq!((found.missed.folders, found.missed.some), (1, vec![drive]));
    // Asked for itself it is read.
    place.ask.folders = place.paths(&["", "drive"]);
    let found = place.found();
    assert_eq!(place.shown(&found), [["a/it", "drive/in/it", "drive/it"]]);
    assert_eq!(found.missed, Missed::default());
}

#[test]
fn what_cannot_be_read_is_counted_and_the_rest_is_found() {
    for no_numbers in [false, true] {
        let (mut place, _) = Place::on(Odd {
            closed: &["closed", "shut"],
            no_numbers,
            ..Odd::default()
        });
        place
            .put("closed/it", "abc")
            .put("closed/in/it", "abc")
            .put("a/shut", "abc")
            .put("b/shut", "abc")
            .put("a/it", "abc")
            .put("b/it", "abc");
        let found = place.found();
        assert_eq!(place.shown(&found), [["a/it", "b/it"]]);
        let missed = &found.missed;
        assert_eq!((missed.folders, missed.files), (1, 2));
        assert_eq!((missed.changing, missed.online), (0, 0));
        let mut some = missed.some.clone();
        some.sort_by(|one, other| one.0.cmp(&other.0));
        let denied = |path| (place.path(path), ErrorKind::PermissionDenied);
        assert_eq!(some, ["a/shut", "b/shut", "closed"].map(denied));
        // By their names they need not be read, but two names may be of one file: a disk that does not
        // say so leaves them out.
        place.ask.by = By::Name;
        let found = place.found();
        let names = [["a/it", "b/it"], ["a/shut", "b/shut"]];
        let (shown, files) = if lists_tell_numbers(no_numbers) {
            (names.as_slice(), 0)
        } else {
            (&names[..1], 2)
        };
        assert_eq!(place.shown(&found), shown);
        assert_eq!((found.missed.folders, found.missed.files), (1, files));
    }
}

#[test]
fn a_file_whose_number_cannot_be_asked_for_is_in_no_group() {
    let (mut place, _) = Place::on(Odd {
        closed: &["shut"],
        no_numbers: true,
        ..Odd::default()
    });
    place.put("a/shut", "abc").put("b/shut", "abc");
    for by in [By::Content, By::NameAndSize, By::Name] {
        place.ask.by = by;
        let found = place.found();
        assert_eq!((found.groups.len(), found.missed.files), (0, 2), "{by:?}");
    }
}

#[test]
fn only_a_few_of_what_was_missed_are_named() {
    let (place, _) = Place::on(Odd {
        closed: &["shut"],
        ..Odd::default()
    });
    for folder in 0..30 {
        place.put(&format!("{folder}/shut"), "abc");
    }
    let missed = place.found().missed;
    assert_eq!((missed.files, missed.some.len()), (30, 10));
}

#[test]
fn a_file_that_changes_as_it_is_read_is_in_no_group() {
    for text in ["abc".to_owned(), long("a")] {
        for no_numbers in [false, true] {
            let (place, _) = Place::on(Odd {
                written: &["log"],
                rewritten: &["data"],
                no_numbers,
                ..Odd::default()
            });
            place
                .put("a", &text)
                .put("b", &text)
                .put("in/log", &text)
                .put("in/data", &text);
            let found = place.found();
            assert_eq!(place.shown(&found), [["a", "b"]]);
            assert_eq!((found.missed.changing, found.missed.files), (2, 0));
        }
    }
}

/// Its time tells nothing: it is as the list says.
#[test]
fn a_file_of_another_size_than_the_list_says_is_in_no_group() {
    for no_numbers in [false, true] {
        for end in ["", "x"] {
            // Of more than the first bytes, and of fewer.
            for text in ["abc".to_owned(), long("")] {
                let (place, _) = Place::on(Odd {
                    longer: &["one"],
                    no_numbers,
                    ..Odd::default()
                });
                place
                    .put("one", format!("{text}{end}!"))
                    .put("two", format!("{text}{end}"))
                    .put("three", format!("{text}{end}"));
                let found = place.found();
                assert_eq!(place.shown(&found), [["three", "two"]]);
                assert_eq!(found.missed.changing, 1);
            }
        }
    }
    // Also when nothing of it is read.
    let (mut place, _) = Place::on(Odd {
        longer: &["one"],
        no_numbers: true,
        ..Odd::default()
    });
    place.put("a/one", "abc").put("b/one", "abc");
    place.ask.by = By::NameAndSize;
    let found = place.found();
    assert_eq!((found.groups.len(), found.missed.changing), (0, 2));
}

/// The lists of Windows have no numbers, so each file is looked at once more.
#[test]
fn a_file_is_what_the_second_look_tells() {
    for by in [By::Content, By::NameAndSize] {
        let (mut place, disk) = Place::on(Odd {
            no_numbers: true,
            no_file: &["folder"],
            fetched_back: &["away"],
            ..Odd::default()
        });
        place.ask.by = by;
        for folder in ["a", "b"] {
            for name in ["folder", "away", "it"] {
                place.put(&format!("{folder}/{name}"), name.repeat(4));
            }
        }
        let found = place.found();
        let is_away = by == By::NameAndSize;
        assert_eq!(found.groups.len(), if is_away { 2 } else { 1 });
        assert_eq!(found.missed.changing, 2);
        assert_eq!(found.missed.online, if is_away { 0 } else { 2 });
        let opened = disk.opened.lock().unwrap();
        assert!(opened.iter().all(|name| name == "it"), "{opened:?}");
    }
}

#[test]
fn what_a_list_does_not_tell_is_asked_for() {
    let (mut place, _) = Place::on(Odd {
        bare: &["bare"],
        ..Odd::default()
    });
    place
        .put("a/bare", "abc")
        .put("it", "abc")
        .put("empty/bare", "");
    let found = place.found();
    assert_eq!(place.shown(&found), [["a/bare", "it"]]);
    assert_eq!((found.files, found.missed), (2, Missed::default()));
    // Windows lists an old time for a file that was changed by another of its names.
    let (late, _) = Place::on(Odd {
        late: &["late"],
        no_numbers: true,
        ..Odd::default()
    });
    late.put("late", "abc").put("on time", "abc");
    let meta = fs::metadata(late.native("late")).unwrap();
    let found = late.found();
    assert_eq!(found.groups[0].files[0].modified, meta.modified().ok());
    // Nothing is known of them, and nothing can be.
    place.vfs.register(Arc::new(Odd {
        bare: &["bare"],
        closed: &["bare"],
        ..Odd::default()
    }));
    assert_eq!(place.found().missed.files, 2);
}

#[test]
fn what_is_only_online_is_not_fetched() {
    let (mut place, disk) = Place::on(Odd {
        online: &["away"],
        ..Odd::default()
    });
    place
        .put("a/away", "abc")
        .put("b/away", "abc")
        .put("a/here", "abc")
        .put("b/here", "abc");
    let found = place.found();
    assert_eq!(place.shown(&found), [["a/here", "b/here"]]);
    assert_eq!((found.missed.online, found.files), (2, 2));
    assert!(!disk.opened.lock().unwrap().contains(&"away".into()));
    // Its name is here.
    place.ask.by = By::NameAndSize;
    let found = place.found();
    assert_eq!((found.groups.len(), found.missed.online), (2, 0));
    let files = found.groups.iter().flat_map(|group| &group.files);
    let online = files
        .filter(|file| file.online)
        .map(|file| file.path.clone());
    assert_eq!(
        online.collect::<Vec<_>>(),
        place.paths(&["a/away", "b/away"])
    );
}

#[test]
fn only_what_may_be_alike_is_opened() {
    let (place, disk) = Place::on(Odd::default());
    place
        .put("alone", "abcd")
        .put("one", "abc")
        .put("two", "abd")
        .link("one", "one again");
    assert_eq!(place.groups(), NONE);
    let mut opened = disk.opened.lock().unwrap().clone();
    opened.retain(|name| name != "one again" && name != "one");
    assert_eq!(opened, ["two"]);
}

#[test]
fn the_system_and_the_insides_of_programs_are_left_out_unless_asked_for() {
    let mut place = Place::new();
    place
        .put("it", "abc")
        .put("sys/it", "abc")
        .put("sys/in/it", "abc")
        .put("code/.git/it", "abc")
        .put("Some.App/Contents/it", "abc")
        .put("My.photoslibrary/it", "abc")
        .put("code/it", "abc")
        // These are the user's.
        .put("sys 2/it", "abc")
        .put("app/it", "abc")
        .put(".github/it", "abc");
    place.ask.system = place.paths(&["sys", "not there"]);
    let users = [".github/it", "app/it", "code/it", "it", "sys 2/it"];
    let of = |found: &Dups| {
        assert_eq!(found.groups.len(), 1);
        let mut files = place.shown(found).remove(0);
        files.sort();
        files
    };
    let found = place.found();
    assert_eq!(of(&found), users);
    assert_eq!((found.files, found.missed.folders), (5, 0));
    let asked = |folders: &[&str]| {
        let ask = Ask {
            folders: place.paths(folders),
            ..place.ask.clone()
        };
        let found = find(&ask, &place.vfs, &CancelToken::new(), &|_| {}).unwrap();
        of(&found)
    };
    // In one of them, or one of them itself.
    assert_eq!(asked(&["sys"]), ["sys/in/it", "sys/it"]);
    assert_eq!(asked(&["code/.git", "code"]), ["code/.git/it", "code/it"]);
    // Only what was asked for of it, not all of it.
    let with = asked(&["", "sys/in"]);
    assert_eq!(with.len(), 6);
    assert!(with.contains(&"sys/in/it".to_owned()));
    let everything = Ask {
        everything: true,
        ..place.ask.clone()
    };
    let found = find(&everything, &place.vfs, &CancelToken::new(), &|_| {}).unwrap();
    assert_eq!(of(&found).len(), 10);
}

/// `/bin` leads to `/usr/bin` on most systems, and both are the system's.
#[test]
#[cfg(unix)]
fn a_chosen_folder_of_the_system_is_looked_through_whole() {
    let mut place = Place::new();
    place
        .put("usr/bin/tool", "abc")
        .put("usr/share/tool", "abc")
        .put("it", "abc");
    std::os::unix::fs::symlink("usr/bin", place.native("bin")).unwrap();
    for system in [["bin", "usr"], ["usr", "bin"], ["usr", "usr"]] {
        place.ask.system = place.paths(&system);
        place.ask.folders = place.paths(&["usr"]);
        assert_eq!(place.groups(), [["usr/bin/tool", "usr/share/tool"]]);
        place.ask.folders = place.paths(&[""]);
        assert_eq!(place.found().files, 1);
    }
}

#[test]
fn a_trash_is_never_entered() {
    for no_numbers in [false, true] {
        let (mut place, _) = Place::on(Odd {
            no_numbers,
            again: Some(("mounted", "home")),
            ..Odd::default()
        });
        place
            .put("home/it", "abc")
            .put("home/share/Trash/files/it", "abc")
            .put("$Recycle.Bin/S-1-5/it", "abc")
            .put(".Trash-1000/files/it", "abc")
            .put("usb/.Trashes/501/it", "abc")
            .put("usb/it", "abc")
            // Not a user's.
            .put(".Trash-notes/it", "abc");
        place.ask.never = place.paths(&["home/share/Trash"]);
        place.ask.everything = true;
        let kept = [".Trash-notes/it", "home/it", "usb/it"];
        assert_eq!(place.groups(), [kept]);
        // Nor when it is asked for, or a folder in it, by whatever way.
        for trash in [
            "home/share/Trash",
            "home/share/Trash/files",
            "$Recycle.Bin",
            ".Trash-1000/files",
        ] {
            place.ask.folders = place.paths(&["home", trash]);
            match place.try_find() {
                Err(Refused::Trash(folder)) => assert_eq!(folder, place.path(trash)),
                other => panic!("{trash}: {other:?}"),
            }
        }
    }
}

#[test]
fn a_trash_is_known_by_its_number_on_another_way_to_it() {
    for no_numbers in [false, true] {
        let (mut place, _) = Place::on(Odd {
            again: Some(("mounted", "home")),
            no_numbers,
            ..Odd::default()
        });
        place
            .put("home/Trash/files/it", "abc")
            .put("home/it", "abc")
            .put("mounted/empty", "")
            .put("it", "abc");
        place.ask.never = place.paths(&["home/Trash"]);
        place.ask.folders = place.paths(&["mounted"]);
        assert_eq!(place.found().files, 1);
        place.ask.folders = place.paths(&["mounted/Trash/files"]);
        assert!(matches!(place.try_find(), Err(Refused::Trash(_))));
    }
}

#[test]
#[cfg(unix)]
fn a_trash_is_known_behind_a_link() {
    let mut place = Place::new();
    place
        .put("data/Trash/files/it", "abc")
        .put("data/it", "abc")
        .put("it", "abc");
    std::os::unix::fs::symlink("data", place.native("home")).unwrap();
    place.ask.never = place.paths(&["home/Trash"]);
    assert_eq!(place.groups(), [["data/it", "it"]]);
    place.ask.folders = place.paths(&["home"]);
    assert_eq!(place.found().files, 1);
    place.ask.folders = place.paths(&["data/Trash"]);
    assert!(matches!(place.try_find(), Err(Refused::Trash(_))));
}

#[test]
fn what_a_copy_writes_just_now_is_left_out() {
    let place = Place::new();
    place
        .put("a/.rf-00000000000000ab-3.rfpart", "abc")
        .put("b", "abc");
    assert_eq!(place.found().files, 1);
}

#[test]
fn folders_that_cannot_be_searched_are_refused() {
    let mut place = Place::new();
    place.put("it", "abc").put("file", "abc");
    let mut with = |folders: Vec<VPath>| {
        place.ask.folders = folders;
        place.try_find().unwrap_err()
    };
    assert!(matches!(with(Vec::new()), Refused::NoFolder));
    let here = VPath::local(std::env::temp_dir()).unwrap();
    let nas = VPath::new(Scheme::Remote, "nas", &["films"]).unwrap();
    match with(vec![here, nas.clone()]) {
        Refused::NotADisk(folder) => assert_eq!(folder, nas),
        other => panic!("{other:?}"),
    }
    for name in ["gone", "file"] {
        let folders = place.paths(&["", name]);
        place.ask.folders = folders;
        match place.try_find() {
            Err(Refused::Io(folder, _)) => assert_eq!(folder, place.path(name)),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_folder_that_was_asked_for_and_cannot_be_read_ends_the_search() {
    let (mut place, _) = Place::on(Odd {
        closed: &["closed"],
        ..Odd::default()
    });
    place.put("closed/it", "abc").put("it", "abc");
    for folders in [["closed", ""], ["", "closed"]] {
        place.ask.folders = place.paths(&folders);
        match place.try_find() {
            Err(Refused::Io(folder, why)) => {
                assert_eq!(folder, place.path("closed"));
                assert_eq!(why.kind(), ErrorKind::PermissionDenied);
            }
            other => panic!("{other:?}"),
        }
    }
}

/// Its list ends early, and what came of it is dropped: then the one that was asked for is read by itself.
#[test]
fn a_folder_that_was_asked_for_is_read_though_the_one_above_it_is_not() {
    let (mut place, _) = Place::on(Odd {
        closed: &["closed"],
        ..Odd::default()
    });
    place.put("closed/in/it", "abc").put("it", "abc");
    place.ask.folders = place.paths(&["", "closed/in"]);
    let found = place.found();
    assert_eq!(place.shown(&found), [["it", "closed/in/it"]]);
    assert_eq!((found.files, found.missed.folders), (2, 1));
}

/// Nothing is said of a file for itself when its folder is counted.
#[test]
fn what_is_in_a_folder_that_cannot_be_read_is_counted_with_it() {
    let (place, _) = Place::on(Odd {
        closed: &["closed"],
        online: &["it"],
        ..Odd::default()
    });
    place.put("closed/it", "abc").put("other", "abc");
    let missed = place.found().missed;
    assert_eq!((missed.folders, missed.files, missed.online), (1, 0, 0));
}

#[test]
#[cfg(unix)]
fn what_is_in_a_chosen_folder_stays_by_whatever_way_it_was_chosen() {
    let mut place = Place::new();
    place
        .put("data/photos/x", "abc")
        .put("data/old/x", "abc")
        .put("more/x", "abc");
    std::os::unix::fs::symlink("data/photos", place.native("photos")).unwrap();
    place.ask.folders = place.paths(&["photos", "data", "more", "data/photos"]);
    let found = place.found();
    let come_upon = ["data/photos", "data", "more", "data/photos"];
    assert_eq!(found.folders, place.paths(&come_upon));
    let goes = pick(&found.groups[0], &Keep::In(found.folders[0].clone()));
    assert_eq!(goes.iter().filter(|goes| **goes).count(), 2);
    // By itself it is what was asked for.
    place.ask.folders = place.paths(&["photos"]);
    assert_eq!(place.found().folders, place.paths(&["photos"]));
}

#[test]
fn a_drive_that_goes_ends_the_search() {
    let (place, _) = Place::on(Odd {
        goes: true,
        ..Odd::default()
    });
    place.put("it", "abc");
    assert!(matches!(place.try_find(), Err(Refused::Io(_, _))));
}

#[test]
fn a_search_can_be_stopped_at_any_time() {
    let place = Place::new();
    for name in 0..20 {
        place.put(&name.to_string(), long("a"));
    }
    let cancel = CancelToken::new();
    cancel.cancel();
    let ended = find(&place.ask, &place.vfs, &cancel, &|_| {});
    assert!(matches!(ended, Err(Refused::Cancelled)));
    // As soon as it begins to compare them.
    let cancel = CancelToken::new();
    let ended = find(&place.ask, &place.vfs, &cancel, &|stage| {
        if matches!(stage, Stage::Comparing { .. }) {
            cancel.cancel();
        }
    });
    assert!(matches!(ended, Err(Refused::Cancelled)));
}

/// In the middle of a file, between two, and as the last one is done.
#[test]
fn a_search_that_is_stopped_reads_no_more() {
    let stopped = |at: usize, files: usize, size: u64| {
        let cancel = CancelToken::new();
        let (place, disk) = Place::on(Odd {
            stops: Some((at, cancel.clone())),
            ..Odd::default()
        });
        for name in 0..files {
            let file = fs::File::create(place.native(&name.to_string())).unwrap();
            file.set_len(size).unwrap();
        }
        let ended = find(&place.ask, &place.vfs, &cancel, &|_| {});
        assert!(matches!(ended, Err(Refused::Cancelled)), "{ended:?}");
        let opened = disk.opened.lock().unwrap().len();
        assert!(opened < 30, "{opened}");
        disk.reads.load(std::sync::atomic::Ordering::Relaxed)
    };
    // Some are being read at that time.
    assert!(stopped(10, 2, 64 << 20) < 30);
    assert!(stopped(10, 200, 10) < 30);
    let all = {
        let (place, disk) = Place::on(Odd::default());
        place.put("one", "abc").put("two", "abc").found();
        disk.reads.load(std::sync::atomic::Ordering::Relaxed)
    };
    assert_eq!(stopped(all, 2, 3), all);
}

#[test]
fn it_tells_how_far_it_is() {
    let place = Place::new();
    let (large, half) = ("x".repeat(6 << 20), "x".repeat(3 << 20));
    for name in 0..12 {
        place.put(&name.to_string(), &large);
        place.put(&format!("other {name}"), format!("{name}{half}"));
    }
    let told = Mutex::new(Vec::new());
    let tell = |stage| told.lock().unwrap().push(stage);
    find(&place.ask, &place.vfs, &CancelToken::new(), &tell).unwrap();
    let mut last = (0, 0);
    let mut times = 0;
    for stage in told.into_inner().unwrap() {
        match stage {
            Stage::Reading { items } => assert!(items <= 24 && times == 0),
            Stage::Comparing {
                files,
                of,
                bytes,
                of_bytes,
            } => {
                assert!(files >= last.0 && files <= of && bytes >= last.1 && bytes <= of_bytes);
                assert_eq!(of, 24);
                (last, times) = ((files, bytes), times + 1);
            }
        }
    }
    assert!(times > 0);
}

#[test]
fn the_group_with_the_most_to_spare_comes_first() {
    let mut place = Place::new();
    place
        .put("b2", "ab")
        .put("b10", "ab")
        .put("b/z", "ab")
        .put("a", "abcde")
        .put("c", "abcde")
        .put("x", "12345")
        .put("w", "12345")
        .put("y1/x", "1")
        .put("y2/x", "1");
    assert_eq!(
        place.groups(),
        [
            vec!["a", "c"],
            vec!["w", "x"],
            vec!["b/z", "b2", "b10"],
            vec!["y1/x", "y2/x"],
        ]
    );
    // The folders that were asked for in their order, and not in that of their names.
    place.ask.folders = place.paths(&["y2", "y1"]);
    assert_eq!(place.groups(), [["y2/x", "y1/x"]]);
}

/// A group of files at `paths` below one folder, each changed at so many seconds.
fn group(files: &[(&str, Option<u64>)]) -> Group {
    let folder = VPath::local(std::env::temp_dir()).unwrap();
    let file = |&(path, seconds): &(&str, Option<u64>)| File {
        path: path
            .split('/')
            .fold(folder.clone(), |at, name| at.join(name).unwrap()),
        size: 1,
        modified: seconds.map(at),
        identity: None,
        other_names: 0,
        online: false,
    };
    Group {
        files: files.iter().map(file).collect(),
    }
}

#[test]
fn all_go_but_the_one_that_the_rule_keeps() {
    let files = group(&[
        ("a/long name", Some(5)),
        ("b/x", Some(3)),
        ("c/x", Some(3)),
        ("d/long name", Some(7)),
        ("e/long name", Some(7)),
    ]);
    let but = |stays: usize| (0..5).map(|at| at != stays).collect::<Vec<_>>();
    assert_eq!(pick(&files, &Keep::Oldest), but(1));
    assert_eq!(pick(&files, &Keep::Newest), but(3));
    assert_eq!(pick(&files, &Keep::ShortestPath), but(1));
}

#[test]
fn a_letter_in_its_parts_makes_no_path_longer() {
    let files = group(&[("12345", None), (SPLIT, None), (WHOLE, None)]);
    assert_eq!(pick(&files, &Keep::ShortestPath), [true, false, true]);
}

#[test]
fn a_file_whose_time_is_not_known_stays() {
    let files = group(&[("a", None), ("b", Some(3)), ("c", Some(5))]);
    assert_eq!(pick(&files, &Keep::Oldest), [false, false, true]);
    assert_eq!(pick(&files, &Keep::Newest), [false, true, false]);
    let files = group(&[("a", None), ("b", None)]);
    assert_eq!(pick(&files, &Keep::Oldest), [false, false]);
}

#[test]
fn what_is_in_a_folder_stays() {
    let files = group(&[("a/x", None), ("a b/x", None), ("a/b/y", None), ("b", None)]);
    let folder = |path: &str| {
        let parts = path.split('/');
        let folder = parts.fold(std::env::temp_dir(), |at, name| at.join(name));
        Keep::In(VPath::local(folder).unwrap())
    };
    assert_eq!(pick(&files, &folder("a")), [false, true, false, true]);
    // All of them are in it, and none.
    assert_eq!(pick(&files, &folder("")), [false; 4]);
    assert_eq!(pick(&files, &folder("c")), [false; 4]);
}

/// Files of a few names in a few folders, each with one of a few contents, or another name of one before.
fn some_files() -> impl Strategy<Value = Vec<(usize, usize, usize, Option<prop::sample::Index>)>> {
    let linked = prop::option::weighted(0.2, any::<prop::sample::Index>());
    prop::collection::vec((0..4usize, 0..6usize, 0..8usize, linked), 0..24)
}

const FOLDERS: [&str; 4] = ["", "a", "a/b", "c"];

/// What a file of the kind `what` holds: some begin alike, and some are as long as others.
fn content(what: usize) -> Vec<u8> {
    let head = 64 << 10;
    match what {
        0 => b"abc".to_vec(),
        1 => b"abd".to_vec(),
        2 => b"abcd".to_vec(),
        3 => vec![b'x'; head],
        4 => vec![b'x'; head + 1],
        5 => [vec![b'x'; head], b"y".to_vec()].concat(),
        6 => vec![b'x'; head * 3],
        _ => [vec![b'x'; head * 2], vec![b'y'; head]].concat(),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn groups_are_the_files_of_the_same_bytes(files in some_files(), no_numbers in any::<bool>()) {
        let (place, _) = Place::on(Odd { no_numbers, ..Odd::default() });
        // The files of each content, each with how many names it has.
        let mut is: Vec<(String, usize, usize)> = Vec::new();
        for (folder, name, what, linked) in files {
            let path = format!("{}/f{name}", FOLDERS[folder]);
            let path = path.trim_start_matches('/').to_owned();
            if is.iter().any(|(there, ..)| *there == path) {
                continue;
            }
            let number = is.len();
            let first = linked.filter(|_| number > 0).map(|linked| linked.get(&is).clone());
            if let Some((first, what, number)) = first {
                place.link(&first, &path);
                is.push((path, what, number));
            } else {
                place.put(&path, content(what));
                is.push((path, what, number));
            }
        }
        let mut expected = Vec::new();
        for what in 0..8 {
            let alike: Vec<_> = is.iter().filter(|it| it.1 == what).collect();
            let mut numbers: Vec<_> = alike.iter().map(|it| it.2).collect();
            numbers.sort_unstable();
            let names = numbers.chunk_by(|a, b| a == b).map(|it| it.len() - 1);
            let mut names: Vec<_> = names.collect();
            names.sort_unstable();
            if names.len() > 1 {
                expected.push((what, names));
            }
        }
        let found = place.found();
        prop_assert_eq!(&found.missed, &Missed::default());
        let mut groups = Vec::new();
        for group in &found.groups {
            let of = |file: &File| fs::read(file.path.as_local().unwrap()).unwrap();
            let bytes = of(&group.files[0]);
            prop_assert!(group.files.iter().all(|file| of(file) == bytes));
            let what = (0..8).find(|&what| content(what) == bytes).unwrap();
            let mut names: Vec<_> = group.files.iter().map(|file| file.other_names).collect();
            names.sort_unstable();
            groups.push((what, names));
            // No two of them are one file.
            let mut numbers: Vec<_> = group.files.iter().map(|file| file.identity).collect();
            numbers.sort_unstable();
            numbers.dedup();
            prop_assert!(numbers.len() == group.files.len() && numbers[0].is_some());
        }
        groups.sort();
        prop_assert_eq!(groups, expected);
    }

    #[test]
    fn one_file_stays_whatever_the_rule(
        files in prop::collection::vec((0..4usize, prop::option::of(0..4u64)), 2..8),
        rule in 0..4usize,
        folder in 0..4usize,
    ) {
        let names: Vec<_> = files.iter().enumerate().map(|(at, (folder, _))| {
            format!("{}/{at}", FOLDERS[*folder]).trim_start_matches('/').to_owned()
        }).collect();
        let files: Vec<_> = names.iter().zip(&files).map(|(name, it)| (name.as_str(), it.1)).collect();
        let mut in_folder = VPath::local(std::env::temp_dir()).unwrap();
        for name in FOLDERS[folder].split('/').filter(|name| !name.is_empty()) {
            in_folder = in_folder.join(name).unwrap();
        }
        let keep = [Keep::Oldest, Keep::Newest, Keep::ShortestPath, Keep::In(in_folder)][rule].clone();
        let goes = pick(&group(&files), &keep);
        prop_assert_eq!(goes.len(), files.len());
        prop_assert!(goes.iter().any(|&goes| !goes));
    }
}
