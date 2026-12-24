//! What other programs ask of the app on macOS (MACX-01, 02): folders dropped on its Dock icon or
//! given to `open -a`, "Reveal in Finder" of the programs that take the app for the file viewer,
//! the app's own URLs, its item in the Services menu, and a click on its Dock icon.
//!
//! macOS says none of it on the command line: it sends Apple events, to an app that runs as to one
//! it has just started for them. [`listen`] takes them from before the app has finished launching,
//! which is before any window is made, and hands each on as an [`Asked`]. Nothing comes elsewhere:
//! there a second start hands its places over.

use std::io;
use std::path::PathBuf;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod imp;

#[cfg(target_os = "macos")]
pub use imp::Listening;

/// What another program asks of the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// To open these: folders, or files, whose folders open with them selected.
    Open(Vec<PathBuf>),
    /// To show these in the folders that hold them, a folder too.
    Reveal(Vec<PathBuf>),
    /// To show its window: its Dock icon was clicked, or it was opened again.
    Show,
}

/// Listens for as long as it lives; nothing asks here.
#[cfg(not(target_os = "macos"))]
#[derive(Debug)]
pub struct Listening(());

/// Hands what other programs ask to `on_asked`, on the thread of the event loop, until the
/// [`Listening`] goes. Call it there, before the loop starts: what the app was started for comes
/// while it finishes launching.
///
/// `on_asked` must only post the work: the program that asks waits for it.
#[cfg(target_os = "macos")]
pub fn listen(on_asked: impl Fn(Asked) + 'static) -> io::Result<Listening> {
    imp::listen(Box::new(on_asked))
}

/// Nothing asks here.
#[cfg(not(target_os = "macos"))]
pub fn listen(_on_asked: impl Fn(Asked) + 'static) -> io::Result<Listening> {
    Ok(Listening(()))
}

/// What a URL of the app asks (`rf_core::identity::URL_SCHEME`): `<scheme>://open?path=<path>`
/// opens the folder or the file's folder, `<scheme>://open?select=<path>` shows the item in the folder
/// that holds it. Paths are absolute, as UTF-8, percent-encoded.
///
/// `None` for anything else. Any web page may hold such a URL, so it can only open what is on this
/// computer's disks: never a path that another computer would answer for (`//server/…`), and no
/// path that is not whole or that climbs (`..`).
pub fn parse_url(url: &str) -> Option<Asked> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case(rf_core::identity::URL_SCHEME) {
        return None;
    }
    let (what, query) = rest.split_once('?')?;
    if what.trim_end_matches('/') != "open" {
        return None;
    }
    // Without the part for a place in a page, which no path holds bare.
    let query = query.split('#').next()?;
    let mut asked = None;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=')?;
        let one = match key {
            "path" => Asked::Open(vec![path_of(value)?]),
            "select" => Asked::Reveal(vec![path_of(value)?]),
            _ => continue,
        };
        // Two places in one URL: which one is meant?
        if asked.replace(one).is_some() {
            return None;
        }
    }
    asked
}

/// The most bytes of a path that another program names. The system itself takes 1,024
/// (`PATH_MAX`); a longer one is no place, but would be shown as one, with every folder on its way.
const LONGEST: usize = 4096;

/// The path that `value` of a URL's query holds: absolute, on this computer, without `..`, and no
/// longer than [`LONGEST`].
fn path_of(value: &str) -> Option<PathBuf> {
    // Three characters stand for a byte at most.
    let text = percent_decoded(value).filter(|_| value.len() <= 3 * LONGEST)?;
    let names_whole = text.starts_with('/') && !text.starts_with("//") && !text.contains('\0');
    let climbs = text.split('/').any(|part| part == "..");
    (names_whole && !climbs && text.len() <= LONGEST).then(|| PathBuf::from(text))
}

/// `text` with each `%XX` as the byte it stands for; `None` when one is cut or no hex, or when the
/// bytes are not UTF-8. A `+` is a plus: this is a path, not a form.
fn percent_decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        if first == b'%' {
            let (hex, after) = after.split_at_checked(2)?;
            let digit = |byte: u8| char::from(byte).to_digit(16);
            bytes.push(u8::try_from(digit(hex[0])? * 16 + digit(hex[1])?).ok()?);
            rest = after;
        } else {
            bytes.push(first);
            rest = after;
        }
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(rest: &str) -> String {
        format!("{}://{rest}", rf_core::identity::URL_SCHEME)
    }

    fn open(path: &str) -> Asked {
        Asked::Open(vec![PathBuf::from(path)])
    }

    #[test]
    fn a_url_names_a_place_to_open_or_an_item_to_show() {
        assert_eq!(
            parse_url(&url("open?path=/Users/me/%EC%82%AC%EC%A7%84")),
            Some(open("/Users/me/사진"))
        );
        assert_eq!(
            parse_url(&url("open?select=/Users/me/a%20b.txt")),
            Some(Asked::Reveal(vec![PathBuf::from("/Users/me/a b.txt")]))
        );
        // As a browser may write it, and with what a later version may add.
        assert_eq!(parse_url(&url("open/?path=/a&new=1#top")), Some(open("/a")));
        assert_eq!(
            parse_url(
                &url("open?path=/a")
                    .to_uppercase()
                    .replace("OPEN?PATH=/A", "open?path=/a")
            ),
            Some(open("/a"))
        );
        // A path's own characters.
        assert_eq!(
            parse_url(&url("open?path=/a+b%26c%3Dd%23e%25")),
            Some(open("/a+b&c=d#e%"))
        );
        assert_eq!(parse_url(&url("open?path=/")), Some(open("/")));
        assert_eq!(
            parse_url(&url("open?path=/a..b/...")),
            Some(open("/a..b/..."))
        );
    }

    #[test]
    fn a_path_longer_than_any_place_is_nothing() {
        let deep = |length: usize| "/a".repeat(length / 2);
        let longest = deep(LONGEST);
        assert_eq!(
            parse_url(&url(&format!("open?path={longest}"))),
            Some(open(&longest))
        );
        let written_out = longest.replace('a', "%61").replace('/', "%2F");
        assert_eq!(
            parse_url(&url(&format!("open?path={written_out}"))),
            Some(open(&longest))
        );
        for length in [LONGEST + 2, 1 << 20] {
            for key in ["path", "select"] {
                let long = url(&format!("open?{key}={}", deep(length)));
                assert_eq!(parse_url(&long), None, "{length}");
            }
        }
    }

    #[test]
    fn a_url_that_asks_for_anything_else_is_nothing() {
        for rest in [
            "",
            "open",
            "open?",
            "open?path",
            "open?path=",
            "open?other=/a",
            "delete?path=/a",
            "open/now?path=/a",
            // Not whole, or not of this computer.
            "open?path=a/b",
            "open?path=~/a",
            "open?path=//server/share",
            "open?path=%2F%2Fserver/share",
            "open?path=file:///a",
            // Climbing, hidden or not.
            "open?path=/a/../b",
            "open?path=/a/%2E%2E/b",
            // Not text.
            "open?path=/a%00b",
            "open?path=/a%",
            "open?path=/a%4",
            "open?path=/a%zz",
            "open?path=/a%+1",
            "open?path=/%FF",
            // Which one?
            "open?path=/a&path=/b",
            "open?path=/a&select=/b",
        ] {
            assert_eq!(parse_url(&url(rest)), None, "{rest}");
        }
        assert_eq!(parse_url("https://open?path=/a"), None);
        assert_eq!(parse_url("open?path=/a"), None);
        assert_eq!(parse_url(""), None);
    }
}
