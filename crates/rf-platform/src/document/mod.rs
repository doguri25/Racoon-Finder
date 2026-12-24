//! Documents of other programs (PRD VIEW-03): who on this computer shows a Word file or a
//! spreadsheet, and whether that program may be handed the one at hand.
//!
//! - **Windows:** the preview handler that is registered for the name ([`handler_of`]). [`show`] has
//!   it draw, and gives pictures of that: only in a program that does nothing else, since a handler
//!   can hang, or end the program that it is in. A file that came from the internet is not handed to
//!   one ([`trust_of`]), as in File Explorer.
//! - **macOS:** Quick Look draws the first page ([`first_page`]) in a process of its own.
//! - **Elsewhere** (Linux, which is for development) nobody shows them.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::{fmt, io};

use serde::{Deserialize, Serialize};

use crate::thumbs::{Thumb, ThumbOutcome};

#[cfg(target_os = "macos")]
use self::macos as imp;
#[cfg(not(any(windows, target_os = "macos")))]
use self::other as imp;
#[cfg(windows)]
use self::windows as imp;

#[cfg(any(windows, test))]
mod beside;
#[cfg(windows)]
mod host;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(windows, target_os = "macos")))]
mod other;
#[cfg(any(windows, test))]
mod pace;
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

/// Whether a file may be handed to a preview handler ([`trust_of`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    Trusted,
    /// It carries the mark of a file from the internet, until someone lets it through.
    Downloaded,
    /// It is on a server that Windows takes for one of the internet, or Windows does not say where
    /// it is.
    Far,
}

/// Whether the file at `path` may be handed to a preview handler. One that was downloaded, or that
/// is on a server of the internet, may not: what is in it can make the program that shows it send
/// the user's sign-in there. Elsewhere than on Windows every file may: the system looks after it.
///
/// It looks at the file: call it on a worker thread.
pub fn trust_of(path: &Path) -> Trust {
    imp::trust_of(path)
}

/// The last zone that is not the internet's (`URLZONE_TRUSTED`): before it are this computer and
/// the local network.
#[cfg(any(windows, test))]
const LAST_TRUSTED: u32 = 2;

/// The zone that `mark` says, the mark of a file from the internet.
#[cfg(any(windows, test))]
fn zone_in(mark: &[u8]) -> Option<u32> {
    let text = String::from_utf8_lossy(mark);
    text.lines().find_map(|line| {
        let (key, zone) = line.split_once('=')?;
        let is_zone = key.trim().eq_ignore_ascii_case("ZoneId");
        is_zone.then(|| zone.trim().parse().ok())?
    })
}

/// The first page of the document at `path` as the system draws it (macOS), its longer side at most
/// `side` pixels; [`ThumbOutcome::None`] elsewhere. Call it on a worker thread: it waits for the
/// system.
pub fn first_page(path: &Path, side: u32) -> ThumbOutcome {
    imp::first_page(path, side)
}

/// How large a document is shown, in pixels of the screen, and how fine that screen is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    width: u16,
    height: u16,
    dpi: u16,
}

impl Size {
    /// The smallest and the largest side: nothing is drawn in less, and more is no screen's.
    const SIDES: (u16, u16) = (64, 4096);

    /// `width` × `height`, or the nearest to it that there is, on a screen that draws nothing larger
    /// than it is.
    pub fn of(width: u32, height: u32) -> Size {
        let (least, most) = Size::SIDES;
        let side = |side| u16::try_from(side).unwrap_or(most).clamp(least, most);
        Size {
            width: side(width),
            height: side(height),
            dpi: 96,
        }
    }

    /// The same on a screen that draws everything `scale` times as large.
    #[must_use]
    pub fn at(self, scale: f32) -> Size {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "it is within the bounds of a number of that kind"
        )]
        let dpi = (scale * 96.0).round().clamp(24.0, 960.0) as u16;
        Size { dpi, ..self }
    }

    /// How many pixels of the screen make an inch; 96 when it draws nothing larger than it is.
    pub fn dpi(self) -> u16 {
        self.dpi
    }

    pub fn width(self) -> u16 {
        self.width
    }

    pub fn height(self) -> u16 {
        self.height
    }
}

/// Where in a document to go; down is more than 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Turn {
    /// As many steps of a mouse's wheel, some three lines each.
    Steps(i32),
    Pages(i32),
    Start,
    End,
}

impl Turn {
    /// In steps, of which `page` make a page and `whole` the longest document.
    #[cfg(any(windows, test))]
    fn steps(self, page: i32, whole: i32) -> i32 {
        match self {
            Turn::Steps(steps) => steps.clamp(-whole, whole),
            Turn::Pages(pages) => pages.saturating_mul(page).clamp(-whole, whole),
            Turn::Start => -whole,
            Turn::End => whole,
        }
    }
}

/// A document to be shown.
#[derive(Clone)]
pub struct Document {
    /// The name of its file, whose extension some handlers go by.
    pub name: OsString,
    pub bytes: Vec<u8>,
    pub handler: Handler,
    pub size: Size,
    /// The folder a copy of it is put in when its handler wants a file. Whoever asks removes it: this
    /// program may be ended at any time.
    pub copies: PathBuf,
}

/// What is in it stays out of every log.
impl fmt::Debug for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Document")
            .field("bytes", &self.bytes.len())
            .field("handler", &self.handler)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// What [`show`] is to do while it shows a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Order {
    Turn(Turn),
    Size(Size),
    End,
}

/// Gives orders to the thread that shows a document, from any other.
#[derive(Clone, Debug)]
pub struct Orders {
    tell: Sender<Order>,
    #[cfg(windows)]
    waker: host::Waker,
}

impl Orders {
    /// Orders for the calling thread, and where that finds them.
    pub fn new() -> (Orders, Receiver<Order>) {
        let (tell, told) = mpsc::channel();
        let orders = Orders {
            tell,
            #[cfg(windows)]
            waker: host::Waker::new(),
        };
        (orders, told)
    }

    pub fn give(&self, order: Order) {
        // When it has ended, there is nothing to do any more.
        let _ = self.tell.send(order);
        #[cfg(windows)]
        self.waker.wake();
    }
}

/// Has the system tell this program the pixels of the screens as they are, for [`show`]. Before
/// anything else that has to do with windows, [`Orders::new`] too.
pub fn see_pixels() {
    #[cfg(windows)]
    host::see_pixels();
}

/// Has the handler of `document` show it, does what the orders say, and tells each new picture of it
/// to `on_picture`, until it is told to end or something fails. Only for a program that does nothing
/// else, on its first thread: see the module. An error where the system has no handlers, when the
/// handler does not show it, and of the kind [`io::ErrorKind::BrokenPipe`] when the handler's own
/// program has ended.
pub fn show(
    document: &Document,
    orders: &Receiver<Order>,
    on_picture: &mut dyn FnMut(&Thumb) -> io::Result<()>,
) -> io::Result<()> {
    #[cfg(windows)]
    return host::show(document, orders, on_picture);
    #[cfg(not(windows))]
    {
        let _ = (document, orders, on_picture);
        Err(io::ErrorKind::Unsupported.into())
    }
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
    fn a_size_is_one_that_can_be_drawn() {
        let sides = |size: Size| (size.width(), size.height());
        assert_eq!(sides(Size::of(800, 1100)), (800, 1100));
        assert_eq!(sides(Size::of(0, 100_000)), (64, 4096));
        let dpi = |scale: f32| Size::of(800, 1100).at(scale).dpi();
        assert_eq!([1.0, 1.5, 0.0, 1e9].map(dpi), [96, 144, 24, 960]);
    }

    #[test]
    fn a_document_is_turned_by_steps() {
        let steps = |turn: Turn| turn.steps(20, 1000);
        assert_eq!(steps(Turn::Steps(-3)), -3);
        assert_eq!(steps(Turn::Pages(2)), 40);
        assert_eq!(steps(Turn::Pages(i32::MIN)), -1000);
        assert_eq!((steps(Turn::Start), steps(Turn::End)), (-1000, 1000));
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
        assert_eq!(trust_of(&file), Trust::Trusted);
    }

    #[test]
    fn a_mark_says_its_zone() {
        for (mark, zone) in [
            (
                "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/?a=1\r\n",
                Some(3),
            ),
            ("[ZoneTransfer]\nzoneid = 0", Some(0)),
            ("[ZoneTransfer]\r\nReferrerUrl=x\r\n", None),
            ("ZoneId=far", None),
            ("", None),
        ] {
            assert_eq!(zone_in(mark.as_bytes()), zone, "{mark}");
        }
        assert!(zone_in(b"ZoneId=2").is_some_and(|zone| zone <= LAST_TRUSTED));
    }
}
