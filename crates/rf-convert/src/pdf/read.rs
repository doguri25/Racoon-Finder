//! What pages say and show.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::Write as _;
use std::sync::Arc;

use rf_preview::pdf::{Document, NoPage, NoPdf, PageSize, read};
use rf_vfs::CancelToken;

use super::beside::Beside;
use super::layers::Layers;
use super::open::LARGEST;
use crate::text::{Gathered, Part, Place, number};
use crate::work::{self, Work, share};
use crate::{Made, NotMade, Password, PictureFormat, picture, whole};

/// How sharp the pictures of pages are, in pixels to a point: 200 to an inch.
const SCALE: f32 = 200.0 / 72.0;
/// The most pixels of one, and the most along a side: many programs open none that is larger.
const PIXELS: f32 = 25_000_000.0;
const SIDE: f32 = 10_000.0;
/// How this system ends its lines.
const END: &str = if cfg!(windows) { "\r\n" } else { "\n" };

fn opened(bytes: Vec<u8>, passwords: &[Password]) -> Result<Document, NotMade> {
    let bytes = Arc::new(bytes);
    work::opened(passwords, |password| {
        read(Arc::clone(&bytes), password).map_err(|why| match why {
            NoPdf::Locked | NoPdf::WrongPassword => NotMade::Password,
            NoPdf::UnknownLock => NotMade::Locked,
            NoPdf::TooLarge => NotMade::TooLarge,
            NoPdf::Broken | NoPdf::NoPages | NoPdf::NoReader => NotMade::Broken,
        })
    })
}

fn unread(why: NoPage) -> NotMade {
    match why {
        NoPage::TooMuch => NotMade::TooMuch,
        NoPage::Failed => NotMade::Broken,
        NoPage::Stopped => NotMade::Cancelled,
    }
}

/// A file with the words of all pages, a blank line between two of them.
pub(super) fn text(work: &mut Work<'_>) -> Result<Vec<Made>, NotMade> {
    let bytes = whole::bytes(work, 0, LARGEST)?;
    let document = opened(bytes, work.passwords)?;
    let count = document.pages().len();
    let mut painter = document.painter();
    let mut text = String::new();
    for index in 0..count {
        whole::checkpoint(work)?;
        let words = painter.words(index).map_err(unread)?;
        let words = words.text(0..words.len());
        if !words.trim().is_empty() {
            if !text.is_empty() {
                text.push_str(END);
            }
            for line in words.lines() {
                text.push_str(line);
                text.push_str(END);
            }
        }
        (work.tell)(share(index + 1, count));
    }
    if text.is_empty() {
        return Err(NotMade::Nothing);
    }
    let name = work.named(".txt");
    whole::one(work, name, |file| Ok(file.write_all(text.as_bytes())?))
}

/// See [`words`](super::words).
pub(super) fn words(
    bytes: Vec<u8>,
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    let mut beside = Beside::of(&bytes);
    let layers = beside.as_mut().ok().and_then(|beside| beside.layers.take());
    let document = opened(bytes, &[])?;
    let count = document.pages().len();
    gathered.set_pages(count);
    let (mut on_pages, mut beyond) = (String::new(), String::new());
    // The lines of each page, where there are more on layers that are not shown.
    let mut lines = Vec::new();
    let mut painter = document.painter();
    for index in 0..count {
        if cancel.is_cancelled() {
            return Err(NotMade::Cancelled);
        }
        if gathered.is_full() {
            gathered.is_cut();
            break;
        }
        let page = number(index + 1);
        // One may be damaged, where the others are not.
        let words = painter.words(index).unwrap_or_default();
        let text = words.text(0..words.len());
        gathered.put(Place::Page(page), false, &text);
        gathered.add_strange(words.nameless);
        if words.is_cut {
            gathered.is_cut();
        }
        if !words.beyond.trim().is_empty() {
            beyond.push_str(&words.beyond);
            beyond.push('\n');
        }
        if text.trim().is_empty() && words.nameless == 0 {
            gathered.no_text_on(page);
        }
        if beside
            .as_ref()
            .is_ok_and(|beside| !beside.values.is_empty())
        {
            on_pages.extend(text.chars().filter(|letter| !letter.is_whitespace()));
        }
        if layers.is_some() {
            lines.push(text.lines().map(str::to_owned).collect());
        }
    }
    drop(painter);
    drop(document);
    gathered.put(Place::HiddenText, true, &beyond);
    if let Some(mut layers) = layers {
        let read = on_layers(&mut layers, &mut lines, gathered, cancel);
        match read {
            Err(why @ (NotMade::Cancelled | NotMade::TooLarge)) => return Err(why),
            Err(_) => gathered.not_read(Part::HeadsAndNotes),
            Ok(()) => {}
        }
    }
    match beside {
        Ok(beside) => beside.put(&on_pages, gathered),
        Err(_) => gathered.not_read(Part::HeadsAndNotes),
    }
    Ok(())
}

/// Keeps what is on `layers`, which are not shown, and is none of the `lines` of its page.
fn on_layers(
    layers: &mut Layers,
    lines: &mut [HashSet<String>],
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    let mut hidden = String::new();
    for alone in [true, false] {
        let bytes = layers.shown(alone).ok_or(NotMade::Broken)?;
        let document = opened(bytes, &[])?;
        let mut painter = document.painter();
        for (index, lines) in lines.iter_mut().enumerate() {
            if cancel.is_cancelled() {
                return Err(NotMade::Cancelled);
            }
            let words = painter.words(index).unwrap_or_default();
            if words.is_cut {
                gathered.is_cut();
            }
            for line in words.text(0..words.len()).lines() {
                if !lines.contains(line) {
                    hidden.push_str(line);
                    hidden.push('\n');
                    lines.insert(line.to_owned());
                }
            }
        }
    }
    gathered.put(Place::HiddenText, true, &hidden);
    Ok(())
}

/// See [`pages`](super::pages).
pub(super) fn pages(
    work: &mut Work<'_>,
    bytes: Vec<u8>,
    format: PictureFormat,
) -> Result<Vec<Made>, NotMade> {
    let room = whole::room(work);
    let document = opened(bytes, work.passwords)?;
    pages_of(work, &document, format, room)
}

/// The pictures of all pages of `document`, with no more than `room` bytes together: a small file can
/// have thousands of pages.
pub(super) fn pages_of(
    work: &mut Work<'_>,
    document: &Document,
    format: PictureFormat,
    mut room: u64,
) -> Result<Vec<Made>, NotMade> {
    let sizes = document.pages();
    let digits = sizes.len().to_string().len().max(2);
    let end = match format {
        PictureFormat::Jpeg => "jpg",
        PictureFormat::Png => "png",
        PictureFormat::WebP => "webp",
    };
    let name = of_folder(&work.named(""));
    let folder = work.place(&name);
    let mut files = whole::Files::default();
    files.folder(folder.clone())?;
    let mut painter = document.painter();
    for (index, size) in sizes.iter().enumerate() {
        whole::checkpoint(work)?;
        let pixels = painter.page(index, scale_of(*size), None).map_err(unread)?;
        let bytes = picture::encoded(&pixels, format, work.cancel)?;
        drop(pixels);
        room = u64::try_from(bytes.len())
            .ok()
            .and_then(|bytes| room.checked_sub(bytes))
            .ok_or(NotMade::TooLarge)?;
        let place = folder.join(format!("{:0digits$}.{end}", index + 1));
        files.file(work, place, |_, file| Ok(file.write_all(&bytes)?))?;
        (work.tell)(share(index + 1, sizes.len()));
    }
    files.keep();
    Ok(vec![Made::new(folder, name)])
}

/// `name` as that of a folder. Without an extension behind it Windows makes one with a dot or a space at
/// its end that nobody can open, and takes some for devices.
fn of_folder(name: &OsStr) -> OsString {
    let Some(text) = name.to_str() else {
        return name.to_owned();
    };
    let text = text.trim_end_matches([' ', '.']);
    // What stands before the first dot is what counts.
    let first = text.split('.').next().unwrap_or_default().trim_end();
    let first = first.to_ascii_uppercase();
    let is_numbered = first.strip_prefix("COM").or(first.strip_prefix("LPT"));
    let is_device = matches!(
        first.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || is_numbered.is_some_and(|number| {
        let mut letters = number.chars();
        matches!(
            letters.next(),
            Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}')
        ) && letters.next().is_none()
    });
    if text.is_empty() || is_device {
        format!("_{text}").into()
    } else {
        text.into()
    }
}

/// How many pixels a point of a page gets.
fn scale_of(page: PageSize) -> f32 {
    let area = page.width * page.height;
    let side = page.width.max(page.height);
    SCALE.min((PIXELS / area).sqrt()).min(SIDE / side)
}
