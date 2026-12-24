//! What comparing two folders shows (SYNC-01, SYNC-02).

mod common;

use std::sync::{Arc, Mutex};

use common::{Two, at, picture};
use rf_core::{EntryKind, Scheme, VPath};
use rf_sync::Side::{Left, Right};
use rf_sync::{Refused, Stage, compare, leaves_out};
#[cfg(target_os = "linux")]
use rf_vfs::NameFolding;
use rf_vfs::{CancelToken, Vfs};

#[test]
fn size_and_time_tell_whether_two_files_are_alike() {
    let two = Two::new();
    two.both("same", "abc", 100)
        .put(Left, "two seconds", "abc", 102)
        .put(Right, "two seconds", "abc", 100)
        .put(Left, "three seconds", "abc", 103)
        .put(Right, "three seconds", "abc", 100)
        .put(Left, "older", "abc", 100)
        .put(Right, "older", "abcd", 200)
        .put(Left, "longer", "abcd", 100)
        .put(Right, "longer", "abc", 100)
        .put(Left, "here", "", 0)
        .put(Right, "there", "", 0);
    assert_eq!(
        two.rows(),
        [
            "here OnlyLeft",
            "longer Differs",
            "older RightNewer",
            "same Same",
            "there OnlyRight",
            "three seconds LeftNewer",
            "two seconds Same",
        ]
    );
}

#[test]
fn the_bytes_tell_it_when_asked() {
    let mut two = Two::new();
    let long = "0123456789".repeat(300_000);
    let other_end = format!("{}x", &long[..long.len() - 1]);
    two.put(Left, "alike", "abc", 500)
        .put(Right, "alike", "abc", 100)
        .put(Left, "not alike", "abc", 100)
        .put(Right, "not alike", "abd", 100)
        .put(Left, "newer", "abc", 100)
        .put(Right, "newer", "abd", 200)
        .put(Left, "long", &long, 100)
        .put(Right, "long", &long, 200)
        .put(Left, "long, other end", &long, 100)
        .put(Right, "long, other end", &other_end, 100)
        .put(Left, "longer", "abcd", 100)
        .put(Right, "longer", "abc", 100)
        .put(Left, "empty", "", 100)
        .put(Right, "empty", "", 900);
    two.ask.content = true;
    assert_eq!(
        two.rows(),
        [
            "alike Same",
            "empty Same",
            "long Same",
            "long, other end Differs",
            "longer Differs",
            "newer RightNewer",
            "not alike Differs",
        ]
    );
}

#[test]
fn folders_come_first_and_each_before_what_is_in_it() {
    let two = Two::new();
    two.both("z/b10", "", 0)
        .both("z/b9", "", 0)
        .put(Left, "z/a/deep", "", 0)
        .put(Right, "m/only", "", 0)
        .both("a", "", 0)
        .dir(Left, "empty");
    let compared = two.compared();
    assert_eq!(
        picture(&compared),
        [
            "empty OnlyLeft",
            "m OnlyRight",
            "m/only OnlyRight",
            "z Same",
            "z/a OnlyLeft",
            "z/a/deep OnlyLeft",
            "z/b9 Same",
            "z/b10 Same",
            "a Same",
        ]
    );
    let ends: Vec<_> = compared.rows.iter().map(|row| row.end).collect();
    assert_eq!(ends, [1, 3, 3, 8, 6, 6, 7, 8, 9]);
    assert_eq!(compared.children(None).collect::<Vec<_>>(), [0, 1, 3, 8]);
    assert_eq!(compared.children(Some(3)).collect::<Vec<_>>(), [4, 6, 7]);
    assert_eq!(compared.children(Some(0)).count(), 0);
    let deep = two.ask.right.join("z").unwrap().join("a").unwrap();
    assert_eq!(compared.path(5, Right), Some(deep.join("deep").unwrap()));
}

/// The name of the letter `한` whole and in its parts, as macOS writes it.
#[cfg(target_os = "linux")]
const WHOLE: &str = "\u{d55c}.txt";
#[cfg(target_os = "linux")]
const SPLIT: &str = "\u{1112}\u{1161}\u{11ab}.txt";

#[test]
#[cfg(target_os = "linux")]
fn names_are_paired_as_the_looser_disk_tells_them_apart() {
    let mut two = Two::new();
    two.put(Left, "Readme", "", 0)
        .put(Right, "README", "", 0)
        .put(Left, SPLIT, "", 0)
        .put(Right, WHOLE, "", 0);
    let exact = two.rows();
    assert_eq!(exact.len(), 4, "{exact:?}");
    two.ask.folding = NameFolding::Case;
    let by_case = two.rows();
    assert_eq!(by_case.len(), 3, "{by_case:?}");
    assert!(by_case.contains(&"Readme Same".to_owned()));
    two.ask.folding = NameFolding::CaseAndForm;
    let compared = two.compared();
    assert_eq!(
        picture(&compared),
        ["Readme Same".to_owned(), format!("{SPLIT} Same")]
    );
    let right = |at: usize| compared.path(at, Right).unwrap();
    assert_eq!(right(0).file_name().unwrap(), "README");
    assert_eq!(right(1).file_name().unwrap(), WHOLE);
}

#[test]
#[cfg(target_os = "linux")]
fn one_name_twice_is_left_alone() {
    let mut two = Two::new();
    two.ask.folding = NameFolding::Case;
    // The other side has one of the two, or neither, or a third spelling.
    two.both("a", "", 0)
        .put(Left, "A", "", 0)
        .put(Left, "B/in it", "", 0)
        .put(Left, "b/in it", "", 0)
        .put(Right, "cD", "", 0)
        .put(Left, "Cd", "", 0)
        .put(Left, "CD", "", 0);
    let mut rows = two.rows();
    rows.sort();
    assert_eq!(
        rows,
        [
            "A OnlyLeft NameTwice",
            "B OnlyLeft NameTwice",
            "CD OnlyLeft NameTwice",
            "Cd OnlyLeft NameTwice",
            "a Same",
            "b OnlyLeft NameTwice",
            "cD OnlyRight NameTwice",
        ]
    );
}

#[test]
fn a_file_beside_a_folder_is_left_alone() {
    let two = Two::new();
    two.put(Left, "it/deep", "", 0).put(Right, "it", "", 0);
    assert_eq!(two.rows(), ["it Differs KindDiffers"]);
}

#[test]
#[cfg(unix)]
fn links_are_compared_by_where_they_lead_and_never_followed() {
    use std::os::unix::fs::symlink;
    let two = Two::new();
    two.both("folder/file", "", 0);
    for (side, name, target) in [
        (Left, "alike", "folder"),
        (Right, "alike", "folder"),
        (Left, "not alike", "folder"),
        (Right, "not alike", "elsewhere"),
        (Left, "round", "."),
    ] {
        symlink(target, two.folder(side).join(name)).unwrap();
    }
    assert_eq!(
        two.rows(),
        [
            "folder Same",
            "folder/file Same",
            "alike Same",
            "not alike Differs",
            "round OnlyLeft",
        ]
    );
}

#[test]
fn what_the_system_and_a_copy_keep_is_left_out() {
    let two = Two::new();
    two.dir(Left, "System Volume Information/in it")
        .dir(Right, "$Recycle.Bin")
        .dir(Left, ".Trash-1000")
        .dir(Left, ".Trash-notes")
        .put(Right, ".rf-00000000000000ab-3.rfpart", "", 0)
        .put(Left, "folder/.rf-00000000000000ab-4.rfpart", "", 0)
        .put(Left, "folder/lost+found", "", 0);
    assert_eq!(
        two.rows(),
        [
            ".Trash-notes OnlyLeft",
            "folder OnlyLeft",
            "folder/lost+found OnlyLeft",
        ]
    );
    assert!(leaves_out("pagefile.sys".as_ref(), true));
    assert!(!leaves_out("pagefile.sys".as_ref(), false));
    assert!(!leaves_out("a.rfpart".as_ref(), true));
}

#[test]
fn folders_that_cannot_be_compared_are_refused() {
    let mut two = Two::new();
    two.dir(Left, "in it").put(Left, "file", "", 0);
    let vfs = Vfs::with_local();
    let left = two.ask.left.clone();
    let mut beside = |right: VPath| {
        two.ask.right = right;
        two.try_compare(&vfs).unwrap_err()
    };
    assert!(matches!(beside(left.clone()), Refused::SameFolder));
    let inside = left.join("in it").unwrap();
    assert!(matches!(beside(inside), Refused::OneInTheOther));
    let above = left.parent().unwrap();
    assert!(matches!(beside(above), Refused::OneInTheOther));
    let gone = left.parent().unwrap().join("gone").unwrap();
    assert!(matches!(beside(gone), Refused::Io(Right, _)));
    let file = left.parent().unwrap().join("a file").unwrap();
    std::fs::write(file.as_local().unwrap(), "").unwrap();
    assert!(matches!(beside(file), Refused::Io(Right, _)));
    let nas = VPath::new(Scheme::Remote, "nas", &["films"]).unwrap();
    assert!(matches!(beside(nas), Refused::NotADisk(Right)));
}

#[test]
#[cfg(unix)]
fn one_folder_by_way_of_a_link_is_refused_too() {
    let mut two = Two::new();
    let link = two.root.path().join("link");
    std::os::unix::fs::symlink("left", &link).unwrap();
    two.ask.right = VPath::local(&link).unwrap();
    let vfs = Vfs::with_local();
    assert!(matches!(two.try_compare(&vfs), Err(Refused::SameFolder)));
}

#[test]
fn a_cancelled_comparison_ends() {
    let two = Two::new();
    two.both("a", "", 0);
    let cancel = CancelToken::new();
    cancel.cancel();
    let ended = compare(&two.ask, &Vfs::with_local(), &cancel, &|_| {});
    assert!(matches!(ended, Err(Refused::Cancelled)));
}

#[test]
fn what_a_list_says_of_a_file_is_kept() {
    let two = Two::new();
    two.put(Left, "a", "abc", 7).dir(Right, "b");
    let compared = two.compared();
    let (folder, file) = (&compared.rows[0], &compared.rows[1]);
    let left = file.left.as_ref().unwrap();
    assert_eq!((left.size, left.modified), (3, Some(at(7))));
    assert_eq!((&left.name, left.online_only), (&None, false));
    assert!(file.right.is_none() && !file.is_dir());
    assert_eq!(folder.right.as_ref().unwrap().kind, EntryKind::Dir);
    assert!(folder.is_dir());
}

#[test]
fn it_tells_how_far_it_is() {
    let mut two = Two::new();
    two.ask.content = true;
    let long = "x".repeat(6 << 20);
    for name in 0..40 {
        two.both(&name.to_string(), &long, 0);
    }
    let told = Arc::new(Mutex::new(Vec::new()));
    let hears = Arc::clone(&told);
    let tell = move |stage| hears.lock().unwrap().push(stage);
    compare(&two.ask, &Vfs::with_local(), &CancelToken::new(), &tell).unwrap();
    for stage in &*told.lock().unwrap() {
        match stage {
            Stage::Reading { items } => assert!(*items <= 80),
            Stage::Comparing { files, of, bytes } => {
                assert!(*files <= 40 && *of == 40 && *bytes <= 240 << 20);
            }
        }
    }
}
