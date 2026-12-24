//! Documents of other programs (PRD VIEW-03): who on this computer shows a Word file or a
//! spreadsheet, and whether that program may be handed the one at hand.
//!
//! - **Windows:** the preview handler that is registered for the name ([`handler_of`]). It is run
//!   by the program that shows documents, never here: the module only finds it. A file that came
//!   from the internet is not handed to one ([`is_trusted`]), as in File Explorer.
//! - **macOS:** Quick Look draws the first page ([`first_page`]) in a process of its own.
//! - **Elsewhere** (Linux, which is for development) nobody shows them.

use std::ffi::OsStr;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::thumbs::ThumbOutcome;

#[cfg(target_os = "macos")]
use self::macos as imp;
#[cfg(not(any(windows, target_os = "macos")))]
use self::other as imp;
#[cfg(windows)]
use self::windows as imp;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(windows, target_os = "macos")))]
mod other;
#[cfg(windows)]
mod windows;

/// The extensions of what a word processor, a spreadsheet or the like writes, in small letters and
/// in order.
const DOCUMENTS: [&str; 38] = [
    "cell", "doc", "docm", "docx", "dot", "dotx", "eml", "hwp", "hwpx", "hwt", "key", "msg",
    "numbers", "odp", "ods", "odt", "one", "oxps", "pages", "pot", "potx", "pps", "ppsx", "ppt",
    "pptm", "pptx", "rtf", "show", "vsd", "vsdx", "wps", "xls", "xlsb", "xlsm", "xlsx", "xlt",
    "xltx", "xps",
];

/// Whether `name` is that of a document another program shows.
pub fn is_named(name: &OsStr) -> bool {
    extension_of(name).is_some_and(|extension| DOCUMENTS.contains(&extension.as_str()))
}

/// The extension of `name` in small letters.
fn extension_of(name: &OsStr) -> Option<String> {
    let extension = Path::new(name).extension()?.to_str()?;
    Some(extension.to_lowercase())
}

/// The program that shows files of a kind: on Windows the class of its preview handler, as
/// `{8-4-4-4-12}`.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Handler(String);

impl Handler {
    /// The handler whose class is `text`, when that is one: what is asked for may come from the
    /// registry or over a pipe.
    pub fn of(text: &str) -> Option<Handler> {
        let inside = text.trim().strip_prefix('{')?.strip_suffix('}')?;
        let mut parts = inside.split('-');
        for length in [8, 4, 4, 4, 12] {
            let part = parts.next()?;
            if part.len() != length || !part.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
        }
        if parts.next().is_some() {
            return None;
        }
        Some(Handler(format!("{{{}}}", inside.to_ascii_uppercase())))
    }

    /// Its class, as `{8-4-4-4-12}` in capitals.
    pub fn class(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Handler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The preview handler that shows files named like `name` (Windows); `None` when there is none.
/// It looks into the registry: call it on a worker thread.
pub fn handler_of(name: &OsStr) -> Option<Handler> {
    imp::handler_of(&extension_of(name)?)
}

/// Whether the file at `path` may be handed to a preview handler. One that was downloaded, or that
/// is on a server of the internet, may not: what is in it can make the program that shows it send
/// the user's sign-in there. When Windows does not say where it is from, it may not either.
/// Elsewhere every file may: the system looks after it.
///
/// It looks at the file: call it on a worker thread.
pub fn is_trusted(path: &Path) -> bool {
    imp::is_trusted(path)
}

/// The first page of the document at `path` as the system draws it (macOS), its longer side at most
/// `side` pixels; [`ThumbOutcome::None`] elsewhere. Call it on a worker thread: it waits for the
/// system.
pub fn first_page(path: &Path, side: u32) -> ThumbOutcome {
    imp::first_page(path, side)
}

/// Whether the system draws the first page of documents itself ([`first_page`]).
pub const DRAWS_PAGES: bool = imp::DRAWS_PAGES;

/// Whether the system has preview handlers ([`handler_of`]).
pub const HAS_HANDLERS: bool = imp::HAS_HANDLERS;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_is_known_by_its_name() {
        for name in ["a.docx", "보고서.HWPX", "표.v2.xlsx", "x.rtf", "공문.hwp"] {
            assert!(is_named(OsStr::new(name)), "{name}");
        }
        for name in ["docx", ".docx", "a.txt", "a.pdf", "a.docx.bak", "a.", ""] {
            assert!(!is_named(OsStr::new(name)), "{name}");
        }
        assert!(
            DOCUMENTS
                .iter()
                .all(|extension| *extension == extension.to_lowercase())
        );
    }

    #[test]
    fn a_class_is_taken_only_as_one() {
        let class = "{A42C2CCB-67D3-46FA-ABE6-7D2F3488C7A3}";
        let handler = Handler::of(&format!(" {} ", class.to_lowercase())).expect("a class");
        assert_eq!(handler.class(), class);
        for text in [
            "",
            "{}",
            "A42C2CCB-67D3-46FA-ABE6-7D2F3488C7A3",
            "{A42C2CCB-67D3-46FA-ABE6-7D2F3488C7A}",
            "{A42C2CCB-67D3-46FA-ABE6-7D2F3488C7AG}",
            "{A42C2CCB-67D3-46FA-ABE6-7D2F3488C7A3-1}",
            "{A42C2CCB67D3-46FA-ABE6-7D2F3488C7A3}",
        ] {
            assert_eq!(Handler::of(text), None, "{text}");
        }
    }

    #[test]
    fn nobody_shows_a_kind_that_nobody_knows() {
        assert_eq!(handler_of(OsStr::new("a.nobody-knows-this")), None);
        assert_eq!(handler_of(OsStr::new("no extension")), None);
        if !HAS_HANDLERS {
            assert_eq!(handler_of(OsStr::new("a.rtf")), None);
        }
    }

    /// Every Windows with a desktop shows rich text by itself.
    #[cfg(windows)]
    #[test]
    fn windows_shows_rich_text() {
        let handler = handler_of(OsStr::new("a.RTF")).expect("a handler of rich text");
        assert_eq!(Handler::of(handler.class()), Some(handler));
    }

    #[test]
    fn a_file_of_this_computer_is_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("보고서 #1 100%.rtf");
        std::fs::write(&file, b"{\\rtf1 a}").unwrap();
        assert!(is_trusted(&file));
    }

    /// As a browser marks what it downloads.
    #[cfg(windows)]
    #[test]
    fn a_downloaded_file_is_not_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("받은 #1 100%.rtf");
        std::fs::write(&file, b"{\\rtf1 a}").unwrap();
        let mark = dir.path().join("받은 #1 100%.rtf:Zone.Identifier");
        std::fs::write(&mark, b"[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
        assert!(!is_trusted(&file));
        // One of the local network, and one the user has let through.
        std::fs::write(&mark, b"[ZoneTransfer]\r\nZoneId=1\r\n").unwrap();
        assert!(is_trusted(&file));
        std::fs::remove_file(&mark).unwrap();
        assert!(is_trusted(&file));
    }
}
