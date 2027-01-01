//! Paths of every system, on whichever one runs the tests.

use proptest::prelude::*;

use super::*;

/// A computer whose folders are all in their usual places below `home`.
fn computer(system: System, home: &str) -> Here {
    let between = if system == System::Windows { '\\' } else { '/' };
    let videos = if system == System::MacOs {
        "Movies"
    } else {
        "Videos"
    };
    let below = [
        (Known::Desktop, "Desktop"),
        (Known::Documents, "Documents"),
        (Known::Downloads, "Downloads"),
        (Known::Pictures, "Pictures"),
        (Known::Music, "Music"),
        (Known::Videos, videos),
    ];
    let below = below.map(|(known, name)| (known, format!("{home}{between}{name}")));
    let folders = [(Known::Home, home.to_owned())].into_iter().chain(below);
    Here {
        system,
        folders: folders.collect(),
    }
}

fn windows() -> Here {
    computer(System::Windows, r"C:\Users\kim")
}

fn mac() -> Here {
    computer(System::MacOs, "/Users/kim")
}

fn linux() -> Here {
    computer(System::Linux, "/home/kim")
}

/// `here` with its folder `known` at `path`.
fn moved(mut here: Here, known: Known, path: &str) -> Here {
    here.folders.retain(|(there, _)| *there != known);
    here.folders.push((known, path.to_owned()));
    here
}

fn said(text: &str) -> Place {
    Place::from(text.to_owned())
}

/// The path that `text` is on the computer `here`.
fn path(text: &str, here: &Here) -> Result<String, NoPlace> {
    said(text).here(here).map(|spot| match spot {
        Spot::Native(path) => path,
        Spot::Uri(uri) => panic!("an address: {uri}"),
    })
}

/// Where what is at `native` on the one computer is on the other.
fn taken(native: &str, from: &Here, to: &Here) -> Result<String, NoPlace> {
    path(Place::of(native, from).as_str(), to)
}

#[test]
fn documents_go_to_documents_of_the_other_computer() {
    let (windows, mac, linux) = (windows(), mac(), linux());
    let lesson = r"C:\Users\kim\Documents\수업\2학기";
    assert_eq!(
        Place::of(lesson, &windows).as_str(),
        "known:documents/수업/2학기"
    );
    assert_eq!(
        taken(lesson, &windows, &mac),
        Ok("/Users/kim/Documents/수업/2학기".to_owned())
    );
    assert_eq!(
        taken("/Users/kim/Documents/수업/2학기", &mac, &windows),
        Ok(lesson.to_owned())
    );
    assert_eq!(
        taken("/Users/kim/Movies/a.mp4", &mac, &linux),
        Ok("/home/kim/Videos/a.mp4".to_owned())
    );
    // The folder itself, and one that OneDrive has moved.
    let school = moved(
        computer(System::Windows, r"C:\Users\teacher"),
        Known::Documents,
        r"C:\Users\teacher\OneDrive - 학교\문서",
    );
    assert_eq!(
        taken(r"C:\Users\teacher\OneDrive - 학교\문서", &school, &windows),
        Ok(r"C:\Users\kim\Documents".to_owned())
    );
    assert_eq!(
        taken(lesson, &windows, &school),
        Ok(r"C:\Users\teacher\OneDrive - 학교\문서\수업\2학기".to_owned())
    );
    // Documents that are a whole drive, or on a server.
    let drive = moved(
        computer(System::Windows, r"C:\Users\a"),
        Known::Documents,
        r"D:\",
    );
    assert_eq!(
        taken(lesson, &windows, &drive),
        Ok(r"D:\수업\2학기".to_owned())
    );
    assert_eq!(
        taken(r"D:\", &drive, &windows),
        Ok(r"C:\Users\kim\Documents".to_owned())
    );
    let server = moved(windows.clone(), Known::Documents, r"\\srv\home$\kim");
    assert_eq!(
        taken(r"\\SRV\HOME$\kim\a", &server, &mac),
        Ok("/Users/kim/Documents/a".to_owned())
    );
}

#[test]
fn the_longest_known_folder_wins() {
    let here = windows();
    let of = |native: &str| Place::of(native, &here).as_str().to_owned();
    assert_eq!(of(r"C:\Users\kim\Desktop\a"), "known:desktop/a");
    assert_eq!(of(r"C:\Users\kim\Desktop"), "known:desktop");
    assert_eq!(of(r"C:\Users\kim\src\a"), "known:home/src/a");
    assert_eq!(of(r"C:\Users\kim"), "known:home");
    // Whatever the order, and the home of two that are one.
    let mut turned = here.clone();
    turned.folders.reverse();
    assert_eq!(
        Place::of(r"C:\Users\kim\Desktop\a", &turned).as_str(),
        "known:desktop/a"
    );
    let same = moved(linux(), Known::Desktop, "/home/kim");
    assert_eq!(Place::of("/home/kim/a", &same).as_str(), "known:home/a");
}

#[test]
fn a_folder_that_starts_alike_is_another() {
    assert_eq!(
        Place::of(r"C:\Users\kimchi\a", &windows()).as_str(),
        r"windows:C:\Users\kimchi\a"
    );
    assert_eq!(
        Place::of("/Users/kim2", &mac()).as_str(),
        "macos:/Users/kim2"
    );
    assert_eq!(Place::of("/home", &linux()).as_str(), "linux:/home");
    assert_eq!(
        Place::of(r"D:\Users\kim\a", &windows()).as_str(),
        r"windows:D:\Users\kim\a"
    );
}

#[test]
fn windows_takes_no_heed_of_case() {
    let of = |native: &str, here: &Here| Place::of(native, here).as_str().to_owned();
    assert_eq!(
        of(r"c:\USERS\Kim\documents\A.hwp", &windows()),
        "known:documents/A.hwp"
    );
    let accents = computer(System::Windows, r"C:\Users\Émile");
    assert_eq!(of(r"C:\users\émile\x", &accents), "known:home/x");
    // Letters that Windows does not take for one another.
    let plain = computer(System::Windows, r"C:\Users\kiss");
    for other in [
        r"C:\Users\kıss\x",
        r"C:\Users\kiß\x",
        "C:\\Users\\\u{212a}iss\\x",
    ] {
        assert!(of(other, &plain).starts_with("windows:"), "{other}");
    }
    // The others do.
    assert_eq!(of("/Users/Kim/a", &mac()), "macos:/Users/Kim/a");
}

#[test]
fn a_drive_stays_on_windows_and_is_skipped_on_macos() {
    let place = Place::of(r"D:\자료\a", &windows());
    assert_eq!(place.as_str(), r"windows:D:\자료\a");
    let there = computer(System::Windows, r"C:\Users\lee");
    assert_eq!(path(place.as_str(), &there), Ok(r"D:\자료\a".to_owned()));
    for here in [mac(), linux()] {
        assert_eq!(path(place.as_str(), &here), Err(NoPlace::OtherSystem));
    }
    assert_eq!(path(r"windows:D:\", &there), Ok(r"D:\".to_owned()));
    assert_eq!(path(r"windows:D:\a\", &there), Ok(r"D:\a".to_owned()));
    let volume = Place::of("/Volumes/USB", &mac());
    assert_eq!(path(volume.as_str(), &mac()), Ok("/Volumes/USB".to_owned()));
    assert_eq!(path(volume.as_str(), &linux()), Err(NoPlace::OtherSystem));
    assert_eq!(path(volume.as_str(), &windows()), Err(NoPlace::OtherSystem));
    assert_eq!(path("linux:/", &linux()), Ok("/".to_owned()));
}

#[test]
fn a_folder_the_computer_lacks_is_told() {
    let mut here = linux();
    here.folders.retain(|(known, _)| *known != Known::Videos);
    assert_eq!(path("known:videos/a", &here), Err(NoPlace::NoFolder));
    assert_eq!(
        path("known:music/a", &here),
        Ok("/home/kim/Music/a".to_owned())
    );
    for text in [
        "known:cloud/a",
        "known:",
        "known:Documents",
        "other:a",
        "a",
        "",
    ] {
        assert_eq!(path(text, &here), Err(NoPlace::Unread), "{text}");
    }
}

#[test]
fn no_way_leads_out_of_a_known_folder() {
    for here in [windows(), mac(), linux()] {
        for text in [
            "known:documents/../../x",
            "known:documents/..",
            "known:documents/./x",
            "known:documents//x",
            "known:documents/",
            "known:documents/a/",
            "known:documents/a\0b",
        ] {
            assert_eq!(path(text, &here), Err(NoPlace::BadName), "{text:?}");
        }
    }
    for text in [
        r"known:documents/a\..\b",
        r"known:documents/..\..\x",
        r"known:documents/\\srv\share",
        r"known:documents/C:\x",
        "known:documents/a:b",
        "known:documents/.. ",
        "known:documents/...",
    ] {
        assert_eq!(path(text, &windows()), Err(NoPlace::BadName), "{text}");
    }
    // There it is a name like any other.
    assert_eq!(
        path(r"known:documents/a\..\b", &linux()),
        Ok(r"/home/kim/Documents/a\..\b".to_owned())
    );
}

#[test]
fn a_name_windows_cannot_have_is_skipped_there_alone() {
    for name in [
        "a:b",
        "a?",
        "끝.",
        "끝 ",
        "con",
        "NUL.txt",
        "com1",
        "LPT³.hwp",
        "aux .x",
        "a\tb",
        "\"a\"",
        "a|b",
        "CONIN$",
    ] {
        let text = format!("known:documents/{name}/x");
        assert_eq!(path(&text, &windows()), Err(NoPlace::BadName), "{name}");
        let there = format!("/Users/kim/Documents/{name}/x");
        assert_eq!(path(&text, &mac()), Ok(there), "{name}");
    }
    for name in [
        "console", "com10", "com", "com０", "a.b c", ".git", "수업", "LPT1x",
    ] {
        let there = format!(r"C:\Users\kim\Documents\{name}");
        let text = format!("known:documents/{name}");
        assert_eq!(path(&text, &windows()), Ok(there), "{name}");
    }
}

#[test]
fn a_name_is_asked_about_for_every_system() {
    for system in [System::Windows, System::MacOs, System::Linux] {
        for name in ["", ".", "..", "a/b", "a\0"] {
            assert!(!is_name(name, system), "{name:?}");
        }
        assert!(is_name("a.b", system));
        assert_eq!(is_name("a\\b", system), system != System::Windows);
    }
}

#[test]
fn device_paths_are_refused() {
    for text in [
        r"windows:\\?\C:\x",
        r"windows:\\.\C:\x",
        r"windows:\\.\pipe\x",
        r"windows:\\?\GLOBALROOT\Device\x",
        r"windows:\??\C:\x",
        r"windows:\\?",
    ] {
        assert_eq!(path(text, &windows()), Err(NoPlace::BadName), "{text}");
        assert_eq!(said(text).server(), None, "{text}");
    }
}

#[test]
fn a_server_by_the_device_way_is_refused() {
    for text in [
        r"windows:\\?\UNC\srv\share",
        r"windows:\\.\UNC\srv\share",
        r"windows:\\?\unc\srv\share\a",
    ] {
        assert_eq!(path(text, &windows()), Err(NoPlace::BadName), "{text}");
        assert_eq!(said(text).server(), None, "{text}");
    }
}

#[test]
fn slashes_are_not_windows() {
    for text in [
        "windows://srv/share",
        r"windows:\/srv\share",
        r"windows:/\srv\share",
        r"windows:\\srv/share",
        r"windows:\\srv\share/a",
        "windows:C:/x",
        r"windows:C:\x/y",
    ] {
        assert_eq!(path(text, &windows()), Err(NoPlace::BadName), "{text}");
        assert_eq!(said(text).server(), None, "{text}");
    }
}

#[test]
fn a_drive_without_its_root_is_refused() {
    for text in [
        "windows:C:x",
        "windows:C:",
        r"windows:\x",
        "windows:x",
        "windows:",
        r"windows:CC:\x",
        r"windows:1:\x",
        r"windows:가:\x",
        r"windows: C:\x",
    ] {
        assert_eq!(path(text, &windows()), Err(NoPlace::BadName), "{text}");
    }
}

#[test]
fn a_path_of_windows_has_plain_names_alone() {
    for text in [
        r"windows:C:\a\..\b",
        r"windows:C:\\a",
        r"windows:C:\a\\b",
        r"windows:C:\a\\",
        r"windows:C:\a:b",
        r"windows:C:\a.",
        r"windows:C:\NUL",
        r"windows:\\srv\share\..\x",
        r"windows:\\srv\share\\",
    ] {
        assert_eq!(path(text, &windows()), Err(NoPlace::BadName), "{text}");
        assert_eq!(said(text).server(), None, "{text}");
    }
    for text in [
        "macos:a",
        "macos:",
        "macos://a",
        "macos:/a/../b",
        "macos:/a\0",
    ] {
        assert_eq!(path(text, &mac()), Err(NoPlace::BadName), "{text:?}");
    }
}

#[test]
fn a_server_without_a_share_is_refused() {
    for text in [
        r"windows:\\srv",
        r"windows:\\srv\",
        r"windows:\\srv\\a",
        r"windows:\\\share",
        r"windows:\\..\share",
        "windows:\\\\sr\u{202e}v\\share",
        "windows:\\\\sr\u{200b}v\\share",
    ] {
        assert_eq!(path(text, &windows()), Err(NoPlace::BadName), "{text}");
        assert_eq!(said(text).server(), None, "{text}");
    }
    let long = format!(r"windows:\\{}\share", "a".repeat(256));
    assert_eq!(path(&long, &windows()), Err(NoPlace::BadName));
}

#[test]
fn a_server_is_named() {
    // A share is its root with the separator behind it, as the app has it.
    for (text, there) in [
        (r"windows:\\srv\자료", r"\\srv\자료\"),
        (r"windows:\\srv\자료\", r"\\srv\자료\"),
        (r"windows:\\srv\자료\a\b.hwp", r"\\srv\자료\a\b.hwp"),
    ] {
        assert_eq!(path(text, &windows()), Ok(there.to_owned()));
        assert_eq!(said(text).server(), Some("srv"));
    }
    assert_eq!(said(r"windows:\\10.0.0.1\c$\x").server(), Some("10.0.0.1"));
    assert_eq!(
        said(r"windows:\\srv@SSL@8080\DavWWWRoot").server(),
        Some("srv@SSL@8080")
    );
    for text in [r"windows:D:\srv", "known:home/srv", "macos:/srv/share", "x"] {
        assert_eq!(said(text).server(), None);
    }
    // What the system itself chose is not the backup's to say.
    let here = moved(windows(), Known::Documents, r"\\srv\home\kim");
    assert_eq!(
        path("known:documents/a", &here),
        Ok(r"\\srv\home\kim\a".to_owned())
    );
    assert_eq!(said("known:documents/a").server(), None);
}

#[test]
fn places_of_the_app_are_kept_as_they_are() {
    for uri in [
        "shell://computer",
        "shell://trash",
        "collection://시험지 %2F 1",
    ] {
        let place = Place::of_uri(uri).expect("a place");
        for here in [windows(), mac(), linux()] {
            assert_eq!(place.here(&here), Ok(Spot::Uri(uri.to_owned())));
        }
    }
    for uri in [
        r"local:\\srv\share",
        "remote://a/b",
        "archive://a/b",
        "search://a",
        "shell://",
        r"shell://computer/\\srv\share",
        "shell://trash/1",
        "collection://",
        "http://example.com",
        "",
    ] {
        assert!(Place::of_uri(uri).is_none(), "{uri}");
        let text = format!("uri:{uri}");
        assert!(
            said(&text).here(&windows()) == Err(NoPlace::Unread),
            "{uri}"
        );
    }
}

#[test]
fn no_user_name_is_in_a_known_place() {
    for (here, native) in [
        (windows(), r"C:\Users\kim\AppData\a"),
        (windows(), r"c:\users\KIM\Documents\"),
        // Names that Windows itself would not take, which another program made.
        (windows(), r"C:\Users\kim\Documents\끝."),
        (windows(), r"C:\Users\kim\Documents\NUL\a"),
        (mac(), "/Users/kim/Library/a:b"),
        (linux(), "/home/kim/.config/"),
        (linux(), "/home/kim/a\nb"),
    ] {
        let place = Place::of(native, &here);
        assert!(place.as_str().starts_with("known:"), "{native}");
        assert!(!place.as_str().to_lowercase().contains("kim"), "{native}");
    }
    // Nor when the folder is said with a separator at its end.
    let here = computer(System::Windows, r"C:\Users\kim\");
    assert_eq!(Place::of(r"C:\Users\kim\a", &here).as_str(), "known:home/a");
}

#[test]
fn what_is_skipped_is_shown_as_it_was() {
    let shown = |text: &str| said(text).shown();
    assert_eq!(shown(r"windows:D:\자료"), r"D:\자료");
    assert_eq!(shown("known:documents/수업"), "documents/수업");
    assert_eq!(shown("macos:/Volumes/a"), "/Volumes/a");
    assert_eq!(shown("uri:shell://trash"), "shell://trash");
    assert_eq!(shown("odd:a"), "odd:a");
    assert_eq!(
        shown("windows:D:\\a\u{202e}b\nc"),
        "D:\\a\u{fffd}b\u{fffd}c"
    );
    let long = shown(&format!("linux:/{}", "가".repeat(5_000)));
    assert_eq!(long.chars().count(), SHOWN + 1);
    assert!(long.ends_with('…'));
}

#[test]
fn debug_tells_no_path() {
    let here = windows();
    let place = Place::of(r"D:\secret", &here);
    let shown = format!("{place:?} {:?} {here:?}", place.here(&here));
    assert!(
        !shown.contains("secret") && !shown.contains("kim"),
        "{shown}"
    );
}

/// A name that Windows can have.
fn name() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9가-힣 ._()$-]{1,9}"
        .prop_filter("a name of Windows", |name| is_name(name, System::Windows))
}

/// Pieces that a path of Windows is made of, and those it is not.
fn piece() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "\\",
        "\\",
        "\\",
        "\\\\",
        "/",
        "?",
        ".",
        "..",
        ":",
        "C:",
        "c",
        "UNC",
        "srv",
        "share",
        "GLOBALROOT",
        " ",
        "\0",
        "가",
        "|",
    ])
}

proptest! {
    #[test]
    fn a_path_of_windows_comes_back_to_where_it_was(
        root in prop::sample::select(vec![
            r"C:\", r"c:\", r"Z:\", r"C:\Users\", r"C:\Users\kim\", r"c:\users\KIM\documents\",
            r"\\srv\share\", r"\\srv\home$\kim\",
        ]),
        names in prop::collection::vec(name(), 0..5),
    ) {
        let here = moved(windows(), Known::Music, r"\\SRV\home$\kim\music");
        let native = format!("{root}{}", names.join(r"\"));
        let native = if names.is_empty() && !matches!(root, r"C:\" | r"c:\" | r"Z:\" | r"\\srv\share\") {
            native.trim_end_matches('\\').to_owned()
        } else {
            native
        };
        // The folders of the user are written as the system says them.
        let back = taken(&native, &here, &here).map(|path| path.to_lowercase());
        prop_assert_eq!(back, Ok(native.to_lowercase()));
    }

    #[test]
    fn a_path_of_unix_comes_back_to_where_it_was(
        root in prop::sample::select(vec!["/", "/Users/", "/Users/kim/", "/Users/kim/Documents/"]),
        names in prop::collection::vec("[^/\0]{1,9}", 1..5),
    ) {
        prop_assume!(names.iter().all(|name| is_name(name, System::MacOs)));
        let native = format!("{root}{}", names.join("/"));
        prop_assert_eq!(taken(&native, &mac(), &mac()), Ok(native));
    }

    #[test]
    fn what_goes_to_a_server_is_named(
        front in prop::sample::select(vec!["windows:", "windows:\\\\", "windows:C:\\", "known:documents/"]),
        pieces in prop::collection::vec(piece(), 0..12),
    ) {
        let text = format!("{front}{}", pieces.concat());
        let place = said(&text);
        if let Ok(path) = path(&text, &windows()) {
            let server = place.server();
            let starts: Vec<char> = path.chars().take(3).collect();
            if matches!(starts[..2], ['\\' | '/', '\\' | '/']) {
                let server = server.expect("the server is told");
                let front = format!(r"\\{server}\");
                prop_assert!(path.starts_with(&front), "{}", path);
            } else {
                prop_assert!(starts[0].is_ascii_alphabetic() && starts[1..] == [':', '\\'], "{}", path);
                prop_assert_eq!(server, None);
            }
            prop_assert!(path.split('\\').all(|name| name != ".." && name != "."), "{}", path);
            if front.starts_with("known") {
                prop_assert!(path.starts_with(r"C:\Users\kim\Documents"), "{}", path);
            }
        } else {
            prop_assert_eq!(place.server(), None);
        }
    }

    #[test]
    fn any_text_can_be_asked(text in "(known|windows|macos|linux|uri)?:?\\PC{0,20}") {
        let place = said(&text);
        for here in [windows(), mac(), linux()] {
            let _ = place.here(&here);
        }
        let _ = (place.server(), place.shown());
    }
}
