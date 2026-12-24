//! A document of another program in the preview (VIEW-03): who shows it, and the bytes that are
//! handed to that program.
//!
//! - On Windows the preview handler that whoever installed the program installed with it draws it, in
//!   a program apart ([`rf_preview::document`]): the picture comes later, and others when the document
//!   is turned. A handler that hung or fell with two documents in a row ([`STRIKES`]) is not asked
//!   again for a while ([`PAUSE`], REL-05).
//! - On macOS the system draws the first page ([`page_of`]).
//! - What nobody draws shows its facts, or its letters when it is written in some (an e-mail, a
//!   certificate called `server.key`).

use std::ffi::OsStr;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rf_core::{Attributes, VPath};
use rf_platform::document::{self, DRAWS_PAGES, HAS_HANDLERS, Handler, Trust};
use rf_preview::Limits;
use rf_vfs::{CancelToken, Vfs};

use super::{MAX_SIDE, PreviewContent, PreviewImage, followed, loaded, media, refusal};
use crate::loader::is_locked;

/// How long the system may take for the first page.
const PAGE_LATEST: Duration = Duration::from_secs(10);
/// With how many documents in a row a handler may hang or fall.
const STRIKES: usize = 2;
/// How long after the last of them it is not asked: a large program that took too long to start, on a
/// computer that was busy, may be there by then.
const PAUSE: Duration = Duration::from_mins(10);

/// A document of another program.
#[derive(Clone, Debug, PartialEq)]
pub enum DocumentPreview {
    /// No program of this computer shows one like it.
    Nobody,
    /// Windows hands no such file to a handler.
    Withheld(Withheld),
    /// The program that shows them hung or fell with the last ones: it is not asked for a while.
    Paused,
    Drawn {
        by: Drawer,
        /// How it looks now; `None` until it is drawn.
        picture: Option<PreviewImage>,
        /// The program that drew it is gone: the picture stays as it is.
        ended: bool,
    },
}

/// Why a document is not handed to the program that shows such ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Withheld {
    /// It was downloaded, and nobody let it through since.
    Downloaded,
    /// It is in an archive of which that is so.
    InDownloaded,
    /// It is on a server that Windows takes for one of the internet.
    Far,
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

/// The preview of the document at `path`, a file of `length` bytes which shows as `text` by itself;
/// `None` when that shows.
pub(super) fn document_preview(
    path: &VPath,
    length: u64,
    text: &PreviewContent,
) -> Option<PreviewContent> {
    let name = path.file_name()?;
    if !document::is_named(name) {
        return None;
    }
    let is_text = matches!(text, PreviewContent::Text(_));
    if is_text && !is_marked_up(name) {
        return None;
    }
    let by = if DRAWS_PAGES && path.as_local().is_some() {
        Drawer::System
    } else if HAS_HANDLERS {
        match document::handler_of(name) {
            Some(handler) => match kept_from(&handler, path) {
                Some(_) if is_text && reads_well(name) => return None,
                Some(kept) => return Some(PreviewContent::Document(kept)),
                None => Drawer::Program(handler),
            },
            None if is_text => return None,
            None => return Some(PreviewContent::Document(DocumentPreview::Nobody)),
        }
    } else if is_text {
        return None;
    } else {
        return Some(PreviewContent::Plain);
    };
    if length > Limits::PREVIEW.file {
        return Some(PreviewContent::TooLarge);
    }
    Some(PreviewContent::Document(DocumentPreview::Drawn {
        by,
        picture: None,
        ended: false,
    }))
}

/// Whether a document called `name` is written in letters that nobody wants to read.
fn is_marked_up(name: &OsStr) -> bool {
    is_called(name, "rtf") || reads_well(name)
}

/// Whether one called `name` is written in letters that tell what is in it when nobody draws it.
pub fn reads_well(name: &OsStr) -> bool {
    is_called(name, "eml")
}

fn is_called(name: &OsStr, extension: &str) -> bool {
    let own = Path::new(name).extension().and_then(OsStr::to_str);
    own.is_some_and(|own| own.eq_ignore_ascii_case(extension))
}

/// What shows when the document at `path` is not to be handed to `handler`; `None` when it may be.
/// It looks at the file: a worker's.
pub fn kept_from(handler: &Handler, path: &VPath) -> Option<DocumentPreview> {
    // What is in an archive comes from where the archive does.
    let file = path.outermost();
    let withheld = match file.as_local().map_or(Trust::Far, document::trust_of) {
        Trust::Trusted if FALLS.is_out(handler, Instant::now()) => {
            return Some(DocumentPreview::Paused);
        }
        Trust::Trusted => return None,
        Trust::Downloaded if path.as_local().is_some() => Withheld::Downloaded,
        Trust::Downloaded => Withheld::InDownloaded,
        Trust::Far => Withheld::Far,
    };
    Some(DocumentPreview::Withheld(withheld))
}

/// The first page of the document at `path` as the system draws it; `None` when `cancel` stopped the
/// wait for it.
pub(super) fn page_of(path: &VPath, cancel: &CancelToken) -> Option<PreviewContent> {
    media::still_of(path, document::first_page, MAX_SIDE, PAGE_LATEST, cancel)
}

/// The bytes of the document at `path`, or what shows when there are none; `None` when `cancel`
/// stopped it. A cloud drive may have taken its content away since it showed first: that is not
/// fetched.
pub fn document_bytes(
    path: &VPath,
    vfs: &Vfs,
    cancel: &CancelToken,
) -> Option<Result<Vec<u8>, PreviewContent>> {
    let read = || {
        let provider = vfs.provider(path)?;
        let now = followed(provider.as_ref(), path)?;
        if now.attributes.contains(Attributes::OFFLINE) {
            return Ok(Err(PreviewContent::OnlineOnly));
        }
        let _reading = provider.reading(&[path], false, cancel);
        let mut stream = provider.open_read(path)?;
        // One that grew too large since is not read to its end either.
        let bytes = loaded(&mut stream, 0, cancel);
        let refused = |refused| refusal(refused).unwrap_or(PreviewContent::Unavailable);
        Ok::<_, rf_core::Error>(bytes.map_err(refused))
    };
    match read() {
        _ if cancel.is_cancelled() => None,
        Ok(read) => Some(read),
        Err(error) if is_locked(error.kind()) => Some(Err(PreviewContent::Locked)),
        Err(_) => Some(Err(PreviewContent::Unavailable)),
    }
}

/// The handlers that hung or fell in this run of the app.
static FALLS: Falls = Falls(Mutex::new(Vec::new()));

/// The handlers that hung or fell, and have drawn nothing since.
struct Falls(Mutex<Vec<Fallen>>);

struct Fallen {
    handler: Handler,
    /// The documents it did so with, each once: one that is broken says little of the handler.
    with: Vec<VPath>,
    /// When it did with the last of them.
    last: Instant,
}

impl Falls {
    fn is_out(&self, handler: &Handler, now: Instant) -> bool {
        let falls = self.lock();
        let fallen = falls.iter().find(|fallen| fallen.handler == *handler);
        fallen.is_some_and(|fallen| {
            fallen.with.len() >= STRIKES && now.duration_since(fallen.last) < PAUSE
        })
    }

    fn fell(&self, handler: &Handler, path: &VPath, now: Instant) {
        let mut falls = self.lock();
        // What was long ago counts no more.
        falls.retain(|fallen| now.duration_since(fallen.last) < PAUSE);
        match falls.iter_mut().find(|fallen| fallen.handler == *handler) {
            Some(fallen) if fallen.with.contains(path) => {}
            Some(fallen) => {
                fallen.with.push(path.clone());
                fallen.last = now;
            }
            None => falls.push(Fallen {
                handler: handler.clone(),
                with: vec![path.clone()],
                last: now,
            }),
        }
    }

    fn drew(&self, handler: &Handler) {
        self.lock().retain(|fallen| fallen.handler != *handler);
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Fallen>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `handler` hung, or fell, with the document at `path`.
pub fn handler_fell(handler: &Handler, path: &VPath) {
    FALLS.fell(handler, path, Instant::now());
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

    fn on_a_server(name: &str) -> VPath {
        VPath::new(rf_core::Scheme::Remote, "nas", &[name]).expect("a path")
    }

    #[test]
    fn a_handler_that_fell_with_two_documents_in_a_row_is_out_for_a_while() {
        let falls = Falls(Mutex::default());
        let handler = |class| Handler::of(class).expect("a class");
        let one = handler("{A42C2CCB-67D3-46FA-ABE6-7D2F3488C7A3}");
        let other = handler("{A42C2CCB-67D3-46FA-ABE6-7D2F3488C7A4}");
        let at = |name| on_a_server(name);
        let begun = Instant::now();
        falls.fell(&one, &at("a.docx"), begun);
        falls.drew(&one);
        falls.fell(&one, &at("a.docx"), begun);
        // The same one again says nothing new.
        falls.fell(&one, &at("a.docx"), begun);
        assert!(!falls.is_out(&one, begun));
        falls.fell(&other, &at("a.xlsx"), begun);
        falls.fell(&one, &at("b.docx"), begun);
        assert!(falls.is_out(&one, begun));
        assert!(!falls.is_out(&other, begun));
        // Then it is asked again, and may fall once more.
        let later = begun + PAUSE;
        assert!(!falls.is_out(&one, later));
        falls.fell(&one, &at("c.docx"), later);
        assert!(!falls.is_out(&one, later));
        falls.fell(&one, &at("d.docx"), later);
        assert!(falls.is_out(&one, later));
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
        let file = std::fs::File::create(folder.path().join("large.docx")).expect("made");
        file.set_len(Limits::PREVIEW.file + 1).expect("as large");
        assert_eq!(read("large.docx", &go), Some(Err(PreviewContent::TooLarge)));
    }

    #[test]
    fn one_that_is_too_large_is_handed_to_nobody() {
        let path = on_a_server("a.docx");
        let bytes = PreviewContent::Bytes {
            bytes: ZIP.into(),
            truncated: true,
        };
        let shown = document_preview(&path, Limits::PREVIEW.file + 1, &bytes);
        let drawn = matches!(
            shown,
            Some(PreviewContent::Document(DocumentPreview::Drawn { .. }))
        );
        assert!(!drawn, "{shown:?}");
    }

    #[test]
    fn a_letter_reads_well_when_nobody_draws_it() {
        assert!(reads_well(OsStr::new("a.EML")));
        assert!(!reads_well(OsStr::new("a.rtf")));
        assert!(!reads_well(OsStr::new("eml")));
    }
}
