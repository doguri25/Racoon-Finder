//! The Homebrew cask (`installer/macos/homebrew`): the names and the folders it spells itself are
//! the app's ([`rf_core::identity`], [`AppPaths`]), so that `brew uninstall --zap` leaves none of
//! them behind.

use std::path::Path;

use rf_core::identity::{BUNDLE_ID, DISPLAY_NAME, REPOSITORY};
use rf_core::{AppPaths, BaseDirs, Os};

/// Homebrew finds a cask by the name of its file, which is the name of the app's program.
const CASK: &str = include_str!(concat!(
    "../../../installer/macos/homebrew/",
    env!("CARGO_PKG_NAME"),
    ".rb"
));
const PLIST: &str = include_str!("../../../installer/macos/Info.plist");

/// The text in quotes that follows `before`, wherever that is.
fn quoted_after(before: &str) -> &'static str {
    let (_, after) = CASK
        .split_once(before)
        .unwrap_or_else(|| panic!("the cask has no {before}"));
    after.split('"').nth(1).expect("a text in quotes")
}

#[test]
fn the_cask_deletes_what_the_app_writes_and_nothing_else() {
    let home = Path::new("/Users/someone");
    let base = BaseDirs {
        home: Some(home.to_path_buf()),
        temp: "/private/tmp".into(),
        ..BaseDirs::default()
    };
    let exe = Path::new("/Applications/Some.app/Contents/MacOS/some");
    let paths = AppPaths::resolve(Os::MacOs, exe, &base).expect("the layout");
    // The start at sign-in is a file too (`rf_ledger`, `rf_ui::resident`).
    let agent = home.join(format!(
        "Library/LaunchAgents/{BUNDLE_ID}.{}.plist",
        rf_ui::resident::GROUP
    ));
    let mut owned: Vec<String> = paths
        .owned_paths()
        .iter()
        .chain([&agent])
        .map(|path| {
            let inside = path.strip_prefix(home).expect("in the home folder");
            format!("~/{}", inside.display()).replace('\\', "/")
        })
        .collect();
    owned.sort();
    let (_, zap) = CASK.split_once("zap trash: [").expect("a zap");
    let (zap, _) = zap.split_once(']').expect("the list ends");
    let listed: Vec<&str> = zap.split('"').skip(1).step_by(2).collect();
    assert_eq!(listed, owned);
}

#[test]
fn the_cask_has_the_app_s_names() {
    assert_eq!(quoted_after("\n  name "), DISPLAY_NAME);
    assert_eq!(quoted_after("\n  app "), format!("{DISPLAY_NAME}.app"));
    assert_eq!(quoted_after("quit:"), BUNDLE_ID);
    assert_eq!(
        quoted_after("uninstall launchctl:"),
        format!("{BUNDLE_ID}.{}", rf_ui::resident::GROUP)
    );
    let page = format!("https://github.com/{REPOSITORY}");
    assert_eq!(quoted_after("\n  homepage "), page);
    assert!(quoted_after("\n  url ").starts_with(&format!("{page}/releases/download/v")));
}

#[test]
fn the_cask_asks_for_the_macos_the_app_needs() {
    // Ventura, by Homebrew's name.
    assert!(CASK.contains("\n  depends_on macos: :ventura\n"));
    assert!(PLIST.contains("<key>LSMinimumSystemVersion</key>\n\t<string>13.0</string>"));
}
