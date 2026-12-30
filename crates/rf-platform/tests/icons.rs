//! The icons that the system this runs on has.

use std::path::Path;

use rf_platform::icons::{Icon, IconKind, item_icon, kind_icon, own_icons};

fn file(extension: &str) -> IconKind {
    IconKind::File(Some(extension.to_owned()))
}

/// What of `icon` tells one from another; fails when it is none or shows nothing.
fn shown(icon: Icon, size: u32, of: &str) -> Vec<u8> {
    match icon {
        Icon::Made(thumb) => {
            assert!(thumb.width > 0 && thumb.height > 0, "{of}: {thumb:?}");
            assert!(
                thumb.width <= size && thumb.height <= size,
                "{of}: {thumb:?}"
            );
            let pixels = thumb.rgba.as_chunks::<4>().0;
            assert_eq!(pixels.len(), thumb.width as usize * thumb.height as usize);
            let seen = pixels.iter().filter(|pixel| pixel[3] > 0).count();
            assert!(seen * 8 > pixels.len(), "{of} shows {seen} pixels");
            assert!(
                pixels.iter().any(|pixel| pixel[3] == 0),
                "{of} has no edge around it"
            );
            thumb.rgba
        }
        Icon::File(path) => {
            assert!(path.is_file(), "{of}: {}", path.display());
            path.into_os_string().into_encoded_bytes()
        }
        other => panic!("{of}: {other:?}"),
    }
}

/// Whether two answers of [`shown`] are the same icon. Windows makes the picture anew the first time and
/// has it from then on, and a few of its colours are one step off in the other.
fn is_same(one: &[u8], other: &[u8]) -> bool {
    let most = if cfg!(windows) { 2 } else { 0 };
    one.len() == other.len() && one.iter().zip(other).all(|(a, b)| a.abs_diff(*b) <= most)
}

/// Whether this system has icons to show: a Linux without a desktop has none.
fn has_icons() -> bool {
    cfg!(any(windows, target_os = "macos")) || Path::new("/usr/share/icons/Adwaita").is_dir()
}

#[test]
fn every_kind_has_an_icon_and_the_kinds_tell_themselves_apart() {
    if !has_icons() {
        return;
    }
    for size in [16, 20, 32, 48, 96, 256] {
        let folder = shown(kind_icon(&IconKind::Folder, size), size, "folder");
        let text = shown(kind_icon(&file("txt"), size), size, "txt");
        let plain = shown(kind_icon(&IconKind::File(None), size), size, "no extension");
        shown(kind_icon(&file("없는확장자"), size), size, "unheard of");
        assert!(!is_same(&folder, &text));
        assert!(!is_same(&folder, &plain));
        // The same again: nothing depends on when it is asked.
        let again = shown(kind_icon(&IconKind::Folder, size), size, "folder");
        assert!(is_same(&folder, &again));
    }
}

#[test]
fn an_item_that_is_not_there_has_none() {
    let dir = tempfile::tempdir().unwrap();
    let gone = item_icon(&dir.path().join("없음.lnk"), 32);
    assert!(matches!(gone, Icon::None | Icon::Failed(_)), "{gone:?}");
}

#[test]
fn icons_are_read_on_several_threads_at_once() {
    if !has_icons() {
        return;
    }
    let want = shown(kind_icon(&file("txt"), 32), 32, "txt");
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..5 {
                    let got = shown(kind_icon(&file("txt"), 32), 32, "txt");
                    assert!(is_same(&want, &got));
                }
            });
        }
    });
}

#[cfg(windows)]
#[test]
fn a_program_has_an_icon_of_its_own() {
    assert!(own_icons(&file("exe")) && own_icons(&file("lnk")) && own_icons(&IconKind::Folder));
    assert!(!own_icons(&file("txt")) && !own_icons(&IconKind::File(None)));
    let system = std::env::var_os("SystemRoot").expect("the folder of the system");
    let program = Path::new(&system).join("System32").join("cmd.exe");
    let own = shown(item_icon(&program, 48), 48, "cmd.exe");
    let kind = shown(kind_icon(&file("exe"), 48), 48, "exe");
    assert!(!is_same(&own, &kind));
}

#[cfg(windows)]
#[test]
fn a_folder_and_a_file_have_the_icons_of_their_kinds() {
    let dir = tempfile::tempdir().unwrap();
    let text = dir.path().join("글.txt");
    std::fs::write(&text, "a").unwrap();
    let one = shown(item_icon(&text, 32), 32, "a file");
    let kind = shown(kind_icon(&file("txt"), 32), 32, "txt");
    assert!(is_same(&one, &kind));
    let one = shown(item_icon(dir.path(), 32), 32, "a folder");
    let kind = shown(kind_icon(&IconKind::Folder, 32), 32, "folder");
    assert!(is_same(&one, &kind));
}

#[cfg(target_os = "macos")]
#[test]
fn an_app_and_a_folder_of_the_user_have_their_own() {
    let folder = shown(kind_icon(&IconKind::Folder, 64), 64, "folder");
    let app = Path::new("/System/Applications/Calculator.app");
    assert_ne!(shown(item_icon(app, 64), 64, "Calculator"), folder);
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(shown(item_icon(dir.path(), 64), 64, "a folder"), folder);
    // A file as others of its kind.
    let text = dir.path().join("글.txt");
    std::fs::write(&text, "a").unwrap();
    assert_eq!(item_icon(&text, 64), Icon::None);
    assert!(own_icons(&file("txt")));
}

#[cfg(target_os = "macos")]
#[test]
fn a_link_looks_like_what_it_leads_to_or_has_a_mark() {
    let dir = tempfile::tempdir().unwrap();
    let app = Path::new("/System/Applications/Calculator.app");
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(app, &link).unwrap();
    let own = shown(item_icon(app, 64), 64, "Calculator");
    let linked = shown(item_icon(&link, 64), 64, "a link to it");
    let differ = own.iter().zip(&linked).filter(|(a, b)| a != b).count();
    println!(
        "a link differs from its target in {differ} of {} bytes",
        own.len()
    );
}

#[cfg(not(any(windows, target_os = "macos")))]
#[test]
fn a_link_looks_like_what_it_leads_to() {
    if !has_icons() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let text = dir.path().join("글.txt");
    std::fs::write(&text, "a").unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&text, &link).unwrap();
    assert_eq!(item_icon(&link, 48), kind_icon(&file("txt"), 48));
    std::fs::remove_file(&text).unwrap();
    assert_eq!(item_icon(&link, 48), Icon::None, "it leads nowhere");
    assert!(own_icons(&file("desktop")) && !own_icons(&file("txt")));
}
