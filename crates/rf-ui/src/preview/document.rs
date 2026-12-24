//! A document of another program in the preview (VIEW-03): who shows it, and the bytes that are
//! handed to that program.
//!
//! - On Windows the preview handler that whoever installed the program installed with it draws it, in
//!   a program apart ([`rf_preview::document`]): the picture comes later, and others when the document
//!   is turned. A handler that hung or fell twice in a row ([`STRIKES`]) is not asked again until the
//!   app ends (REL-05).
//! - On macOS the system draws the first page ([`page_of`]).
//! - What nobody draws shows its facts, or its letters when it is written in some (an e-mail, a
//!   certificate called `server.key`).

use std::ffi::OsStr;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use rf_core::VPath;
use rf_platform::document::{self, DRAWS_PAGES, HAS_HANDLERS, Handler};
use rf_vfs::{CancelToken, Vfs};

use super::{MAX_SIDE, PreviewContent, PreviewImage, loaded, media, refusal};
use crate::loader::is_locked;

/// How long the system may take for the first page.
const PAGE_LATEST: Duration = Duration::from_secs(10);
/// How often in a row a handler may hang or fall.
const STRIKES: u8 = 2;

/// A document of another program.
#[derive(Clone, Debug, PartialEq)]
pub enum DocumentPreview {
    /// No program of this computer shows one like it.
    Nobody,
    /// It was downloaded, or is on a server of the internet: Windows hands no such file to a handler.
    FromInternet,
    Drawn {
        by: Drawer,
        /// How it looks now; `None` until it is drawn.
        picture: Option<PreviewImage>,
        /// The program that drew it is gone: the picture stays as it is.
        ended: bool,
    },
}

/// Who draws a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Drawer {
    /// The system, its first page alone.
    System,
    /// The program that this handler is of.
    Program(Handler),
}

/// What the state asks for: the document at `path` drawn by `handler`. What becomes of it comes with
/// `generation`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentAsk {
    pub generation: u64,
    pub path: VPath,
    pub handler: Handler,
}

/// What becomes of a document that a program draws.
#[derive(Clone, Debug, PartialEq)]
pub enum DocumentNews {
    /// How it looks now.
    Picture(PreviewImage),
    /// It is not drawn, or no longer: what shows when there is no picture of it.
    Over(PreviewContent),
}

/// The preview of the document at `path`, which shows as `text` by itself; `None` when that shows.
pub(super) fn document_preview(path: &VPath, text: &PreviewContent) -> Option<PreviewContent> {
    let name = path.file_name()?;
    if !document::is_named(name) {
        return None;
    }
    let is_text = matches!(text, PreviewContent::Text(_));
    if is_text && !is_marked_up(name) {
        return None;
    }
    let drawn = |by| {
        PreviewContent::Document(DocumentPreview::Drawn {
            by,
            picture: None,
            ended: false,
        })
    };
    let shown = if DRAWS_PAGES && path.as_local().is_some() {
        drawn(Drawer::System)
    } else if HAS_HANDLERS {
        match document::handler_of(name) {
            Some(_) if !is_trusted(path) => PreviewContent::Document(DocumentPreview::FromInternet),
            Some(handler) if FALLS.is_out(&handler) => PreviewContent::Unavailable,
            Some(handler) => drawn(Drawer::Program(handler)),
            None if is_text => return None,
            None => PreviewContent::Document(DocumentPreview::Nobody),
        }
    } else if is_text {
        return None;
    } else {
        PreviewContent::Plain
    };
    Some(shown)
}

/// Whether a document called `name` is written in letters that nobody wants to read.
fn is_marked_up(name: &OsStr) -> bool {
    let extension = Path::new(name).extension().and_then(OsStr::to_str);
    extension.is_some_and(|extension| {
        extension.eq_ignore_ascii_case("rtf") || extension.eq_ignore_ascii_case("eml")
    })
}

/// Whether the document may be handed to a handler. What is in an archive comes from where the
/// archive does.
fn is_trusted(path: &VPath) -> bool {
    path.outermost()
        .as_local()
        .is_some_and(document::is_trusted)
}

/// The first page of the document at `path` as the system draws it; `None` when `cancel` stopped the
/// wait for it.
pub(super) fn page_of(path: &VPath, cancel: &CancelToken) -> Option<PreviewContent> {
    media::still_of(path, document::first_page, MAX_SIDE, PAGE_LATEST, cancel)
}

/// The bytes of the document at `path`, or what shows when there are none; `None` when `cancel`
/// stopped it.
pub fn document_bytes(
    path: &VPath,
    vfs: &Vfs,
    cancel: &CancelToken,
) -> Option<Result<Vec<u8>, PreviewContent>> {
    let read = || {
        let provider = vfs.provider(path)?;
        let _reading = provider.reading(&[path], false, cancel);
        let mut stream = provider.open_read(path)?;
        // One that grew too large since is not read to its end either.
        Ok::<_, rf_core::Error>(loaded(&mut stream, 0, cancel))
    };
    match read() {
        _ if cancel.is_cancelled() => None,
        Ok(Ok(bytes)) => Some(Ok(bytes)),
        Ok(Err(refused)) => refusal(refused).map(Err),
        Err(error) if is_locked(error.kind()) => Some(Err(PreviewContent::Locked)),
        Err(_) => Some(Err(PreviewContent::Unavailable)),
    }
}

/// The handlers that hung or fell in this run of the app.
static FALLS: Falls = Falls(Mutex::new(Vec::new()));

/// How often in a row each handler hung or fell.
struct Falls(Mutex<Vec<(Handler, u8)>>);

impl Falls {
    fn is_out(&self, handler: &Handler) -> bool {
        let falls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        falls
            .iter()
            .any(|(fell, times)| fell == handler && *times >= STRIKES)
    }

    fn fell(&self, handler: &Handler) {
        let mut falls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match falls.iter_mut().find(|(fell, _)| fell == handler) {
            Some((_, times)) => *times = times.saturating_add(1),
            None => falls.push((handler.clone(), 1)),
        }
    }

    fn drew(&self, handler: &Handler) {
        let mut falls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        falls.retain(|(fell, _)| fell != handler);
    }
}

/// `handler` hung, or fell.
pub fn handler_fell(handler: &Handler) {
    FALLS.fell(handler);
}

/// `handler` drew a document.
pub fn handler_drew(handler: &Handler) {
    FALLS.drew(handler);
}

#[cfg(test)]
mod tests {
    use rf_vfs::VisibilityFilter;

    use super::*;
    use crate::preview::{Ask, PreviewRequest, make_preview};

    fn preview_of(name: &str, bytes: &[u8]) -> PreviewContent {
        let folder = tempfile::tempdir().expect("a folder");
        let file = folder.path().join(name);
        std::fs::write(&file, bytes).expect("written");
        let request = PreviewRequest {
            generation: 1,
            path: VPath::local(&file).expect("a local path"),
            kind: rf_core::EntryKind::File,
            filter: VisibilityFilter::default(),
            ask: Ask::First,
        };
        make_preview(&request, &Vfs::with_local(), &CancelToken::new()).expect("not stopped")
    }

    /// The start of a file that is no text.
    const ZIP: &[u8] = b"PK\x03\x04\x14\x00\x06\x00\x08\x00\x00\x00";

    #[test]
    fn a_document_shows_as_a_program_draws_it_and_never_as_its_bytes() {
        for name in ["보고서.docx", "a.HWP", "a.numbers"] {
            let shown = preview_of(name, ZIP);
            match &shown {
                PreviewContent::Document(DocumentPreview::Drawn {
                    by,
                    picture: None,
                    ended: false,
                }) => assert_eq!(*by == Drawer::System, DRAWS_PAGES, "{name}"),
                PreviewContent::Document(DocumentPreview::Nobody) if HAS_HANDLERS => {}
                PreviewContent::Plain if !HAS_HANDLERS && !DRAWS_PAGES => {}
                other => panic!("{name}: {other:?}"),
            }
        }
        assert!(matches!(
            preview_of("a.bin", ZIP),
            PreviewContent::Bytes { .. }
        ));
        assert_eq!(preview_of("a.docx", b""), PreviewContent::Plain);
    }

    #[test]
    fn what_is_written_in_letters_shows_them_unless_it_is_drawn() {
        let key = b"-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
        assert!(matches!(
            preview_of("server.key", key),
            PreviewContent::Text(_)
        ));
        let rich = br"{\rtf1\ansi A document\par}";
        match preview_of("a.rtf", rich) {
            PreviewContent::Text(_) if !HAS_HANDLERS && !DRAWS_PAGES => {}
            PreviewContent::Document(DocumentPreview::Drawn { by, .. }) => {
                assert_eq!(by == Drawer::System, DRAWS_PAGES);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_handler_that_fell_twice_in_a_row_is_out() {
        let falls = Falls(Mutex::default());
        let [one, other] = ["{A42C2CCB-67D3-46FA-ABE6-7D2F3488C7A3}"; 2].map(Handler::of);
        let (one, other) = (one.expect("a class"), other.expect("a class"));
        assert!(!falls.is_out(&one));
        falls.fell(&one);
        falls.drew(&one);
        falls.fell(&one);
        assert!(!falls.is_out(&one));
        falls.fell(&other);
        assert!(falls.is_out(&one));
    }

    #[test]
    fn the_bytes_of_a_document_are_read_unless_they_cannot_be() {
        let folder = tempfile::tempdir().expect("a folder");
        let at = |name: &str| VPath::local(folder.path().join(name)).expect("a local path");
        std::fs::write(folder.path().join("a.docx"), ZIP).expect("written");
        let vfs = Vfs::with_local();
        let go = CancelToken::new();
        let read = |name: &str, cancel: &CancelToken| document_bytes(&at(name), &vfs, cancel);
        assert_eq!(read("a.docx", &go), Some(Ok(ZIP.to_vec())));
        assert_eq!(read("none", &go), Some(Err(PreviewContent::Unavailable)));
        let stopped = CancelToken::new();
        stopped.cancel();
        assert_eq!(read("a.docx", &stopped), None);
    }
}
