//! The files of the macOS bundle (`installer/macos`): what they tell the system that the app opens
//! is what the app takes (`rf_platform::asked`), under the app's names ([`rf_core::identity`]), and
//! each language of the app has its words. The workflow that packs the bundle
//! (`.github/workflows/demo.yml`) checks the bundle's name and identifier.

use rf_core::identity::{BUNDLE_ID, DISPLAY_NAME, URL_SCHEME};

const PLIST: &str = include_str!("../../../installer/macos/Info.plist");
/// The object that takes the events and the service.
const TAKES: &str = include_str!("../../../crates/rf-platform/src/asked/macos.rs");
/// Each language: its code, its words for the Services menu, and those of the bundle.
const LANGUAGES: [(&str, &str, &str); 2] = [
    (
        "ko",
        include_str!("../../../installer/macos/ko.lproj/ServicesMenu.strings"),
        include_str!("../../../installer/macos/ko.lproj/InfoPlist.strings"),
    ),
    (
        "en",
        include_str!("../../../installer/macos/en.lproj/ServicesMenu.strings"),
        include_str!("../../../installer/macos/en.lproj/InfoPlist.strings"),
    ),
];

/// The text of the plist without its comments and the space between its elements.
fn plist() -> String {
    let mut text = String::new();
    let mut rest = PLIST;
    while let Some((before, comment)) = rest.split_once("<!--") {
        text.push_str(before);
        rest = comment.split_once("-->").expect("a comment ends").1;
    }
    text.push_str(rest);
    text.lines().map(str::trim).collect()
}

/// The strings of the array that follows `key`, wherever it is.
fn strings_of(key: &str) -> Vec<String> {
    let plist = plist();
    let (_, after) = plist
        .split_once(&format!("<key>{key}</key><array>"))
        .unwrap_or_else(|| panic!("Info.plist has no array {key}"));
    let (array, _) = after.split_once("</array>").expect("the array ends");
    array
        .split("<string>")
        .skip(1)
        .map(|item| item.split_once("</string>").expect("the string ends").0)
        .map(str::to_owned)
        .collect()
}

/// The string that follows `key`, wherever it is.
fn string_of(key: &str) -> String {
    let plist = plist();
    let (_, after) = plist
        .split_once(&format!("<key>{key}</key><string>"))
        .unwrap_or_else(|| panic!("Info.plist has no string {key}"));
    after
        .split_once("</string>")
        .expect("the string ends")
        .0
        .to_owned()
}

/// The words that `strings` has for `key`: `"key" = "words";`.
fn words<'a>(strings: &'a str, key: &str) -> Option<&'a str> {
    strings.lines().find_map(|line| {
        line.strip_prefix(&format!("\"{key}\" = \""))?
            .strip_suffix("\";")
    })
}

#[test]
fn the_bundle_opens_its_own_urls_and_folders_beside_finder() {
    assert_eq!(strings_of("CFBundleURLSchemes"), [URL_SCHEME]);
    assert_eq!(string_of("CFBundleURLName"), BUNDLE_ID);
    assert_eq!(
        strings_of("LSItemContentTypes"),
        ["public.folder", "public.volume"]
    );
    // Finder stays the app that opens folders.
    assert_eq!(string_of("LSHandlerRank"), "Alternate");
}

#[test]
fn the_service_calls_the_method_that_takes_it_and_has_words_in_each_language() {
    let message = string_of("NSMessage");
    assert!(
        TAKES.contains(&format!("method({message}:userData:error:)")),
        "nothing takes the service's message {message}"
    );
    // The name under which the running app offers its services: the bundle's.
    assert_eq!(string_of("NSPortName"), DISPLAY_NAME);
    let item = string_of("default");
    assert!(item.contains(DISPLAY_NAME), "{item}");
    assert_eq!(
        strings_of("CFBundleLocalizations"),
        LANGUAGES.map(|(code, ..)| code)
    );
    let asks = "NSAppleEventsUsageDescription";
    for (code, services, bundle) in LANGUAGES {
        let shown = words(services, &item).unwrap_or_else(|| panic!("{code}: no words: {item}"));
        assert!(shown.contains(DISPLAY_NAME), "{code}: {shown}");
        assert!(words(bundle, asks).is_some(), "{code}: no {asks}");
    }
    assert_eq!(words(LANGUAGES[0].2, asks), Some(&*string_of(asks)));
}
