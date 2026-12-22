//! Drawings (SVG), turned into pixels.
//!
//! A drawing is a program of a kind, and often comes from the web. It reads nothing outside itself:
//! a picture it names by a path or an address is left out, and one it carries counts against the
//! bounds. A packed one (`svgz`) is unpacked up to a bound.
//!
//! The library goes one call deeper for each element inside another, up to about a thousand, and a
//! stack that overflows ends the program where a panic would not. So a drawing is read on a thread
//! of its own, whose stack is large enough for that, and one inside another only so deep
//! ([`NESTED`]). What painting it takes is told before ([`cost`]): one that takes too much is drawn
//! smaller, and not at all when that does not help. What reading it takes cannot be told (patterns
//! that use patterns, each ten times): past [`LATEST`] nobody waits for it any more. Nothing stops
//! such a thread, so once [`MOST_LOST`] of them run, no drawing is read until one ends.

use std::io::{Cursor, Read as _};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, LazyLock};
use std::thread;
use std::time::Duration;

use image::ImageReader;
use resvg::tiny_skia;
use resvg::usvg::{ImageHrefResolver, Options, Tree, fontdb};
use rf_vfs::CancelToken;

use crate::picture::decoder_limits;
use crate::{Limits, Picture, Pixels, Refused, checkpoint, cost, guarded};

/// The longest text of a drawing: past it, reading alone takes seconds.
const LONGEST: u64 = 32 * 1024 * 1024;
/// The long side of a drawing's pixels: a smaller one is drawn as large as this, since it has no
/// pixels to lose, and a larger one no larger than `LARGE`.
const SMALL: f32 = 1024.0;
const LARGE: f32 = 4096.0;
/// The least long side a drawing that takes much is drawn at.
const LEAST: f32 = 256.0;
/// The most pixels painting may touch: some seconds.
const WORK: f64 = 1.5e9;
/// How deep a drawing may be inside others.
const NESTED: u32 = 2;
/// The stack of the thread that reads a drawing. Only what is used of it takes memory.
const STACK: usize = 256 * 1024 * 1024;
/// How long a drawing may take.
const LATEST: Duration = Duration::from_secs(15);
/// How many threads may run on with a drawing nobody waits for.
const MOST_LOST: u32 = 2;

/// The threads that run on with a drawing nobody waits for.
static LOST: AtomicU32 = AtomicU32::new(0);

/// The system's fonts, looked for once, when the first drawing with words in it comes.
static FONTS: LazyLock<Arc<fontdb::Database>> = LazyLock::new(|| {
    let mut fonts = fontdb::Database::new();
    fonts.load_system_fonts();
    Arc::new(fonts)
});

pub fn read(bytes: &[u8], limits: Limits, cancel: &CancelToken) -> Result<Picture, Refused> {
    read_until(LATEST, bytes, limits, cancel)
}

fn read_until(
    latest: Duration,
    bytes: &[u8],
    limits: Limits,
    cancel: &CancelToken,
) -> Result<Picture, Refused> {
    let long = u64::try_from(bytes.len()).unwrap_or(u64::MAX) > LONGEST;
    if long || LOST.load(Ordering::Relaxed) >= MOST_LOST {
        return Err(Refused::TooLarge);
    }
    // Without room: what is sent is taken, or the sender learns that nobody waits.
    let (tell, hear) = mpsc::sync_channel(0);
    let (bytes, within) = (bytes.to_vec(), cancel.clone());
    thread::Builder::new()
        .name("drawing".to_owned())
        .stack_size(STACK)
        .spawn(move || {
            let read = guarded(|| draw(&bytes, limits, &within)).unwrap_or(Err(Refused::Broken));
            if tell.send(read).is_err() {
                LOST.fetch_sub(1, Ordering::Relaxed);
            }
        })
        .map_err(|_| Refused::Broken)?;
    match hear.recv_timeout(latest) {
        Ok(read) => read,
        Err(RecvTimeoutError::Timeout) => {
            LOST.fetch_add(1, Ordering::Relaxed);
            Err(Refused::TooLarge)
        }
        Err(RecvTimeoutError::Disconnected) => Err(Refused::Broken),
    }
}

fn draw(bytes: &[u8], limits: Limits, cancel: &CancelToken) -> Result<Picture, Refused> {
    let unpacked;
    let text = if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut out = Vec::new();
        flate2::read::MultiGzDecoder::new(bytes)
            .take(LONGEST + 1)
            .read_to_end(&mut out)
            .map_err(|_| Refused::Broken)?;
        unpacked = out;
        &unpacked[..]
    } else {
        bytes
    };
    if u64::try_from(text.len()).unwrap_or(u64::MAX) > LONGEST {
        return Err(Refused::TooLarge);
    }
    checkpoint(cancel)?;
    let tree = Tree::from_data(text, &options(text, limits)).map_err(|_| Refused::Broken)?;
    checkpoint(cancel)?;

    let size = tree.size();
    let long = size.width().max(size.height());
    let mut side = long.clamp(SMALL, LARGE);
    let (scale, drawn) = loop {
        checkpoint(cancel)?;
        let scale = side / long;
        let drawn = size.to_int_size().scale_by(scale).ok_or(Refused::Broken)?;
        let budget = cost::Budget {
            held: bytes_of(limits),
            work: WORK,
        };
        let canvas = (drawn.width(), drawn.height());
        if limits.hold(canvas.0, canvas.1) && cost::check(&tree, scale, canvas, budget).is_ok() {
            break (scale, drawn);
        }
        side /= 2.0;
        if side < LEAST {
            return Err(Refused::TooLarge);
        }
    };
    let mut canvas =
        tiny_skia::Pixmap::new(drawn.width(), drawn.height()).ok_or(Refused::TooLarge)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut canvas.as_mut(),
    );
    let own = size.to_int_size();
    Ok(Picture {
        pixels: Pixels {
            width: canvas.width(),
            height: canvas.height(),
            rgba: canvas.take_demultiplied(),
        },
        width: own.width(),
        height: own.height(),
    })
}

/// How the drawing `text` is read.
fn options(text: &[u8], limits: Limits) -> Options<'static> {
    let mut options = Options::default();
    if holds(text, b"<text") {
        options.fontdb = Arc::clone(&FONTS);
    }
    // The pixels of the pictures it carries, all together.
    let used = AtomicU64::new(0);
    let depth = AtomicU32::new(0);
    let carried = ImageHrefResolver::default_data_resolver();
    options.image_href_resolver = ImageHrefResolver {
        resolve_data: Box::new(move |mime, data, options| {
            if let Some((width, height)) = declared(&data, limits) {
                let pixels = u64::from(width) * u64::from(height);
                let before = used.fetch_add(pixels, Ordering::Relaxed);
                let held = limits.hold(width, height) && before + pixels <= limits.pixels;
                return held.then(|| carried(mime, data, options)).flatten();
            }
            // No size to look at: a drawing, or nothing that shows.
            if !is_drawing(mime, &data) {
                return None;
            }
            let shown = (depth.fetch_add(1, Ordering::Relaxed) < NESTED)
                .then(|| carried(mime, data, options))
                .flatten();
            depth.fetch_sub(1, Ordering::Relaxed);
            shown
        }),
        resolve_string: Box::new(|_, _| None),
    };
    options
}

/// The size the picture in `data` declares.
fn declared(data: &[u8], limits: Limits) -> Option<(u32, u32)> {
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    reader.limits(decoder_limits(limits));
    reader.into_dimensions().ok()
}

/// Whether `data`, said to be `mime`, is a drawing that is not packed: a packed one could be any
/// size.
fn is_drawing(mime: &str, data: &[u8]) -> bool {
    matches!(mime, "image/svg+xml" | "text/plain") && !data.starts_with(&[0x1f, 0x8b])
}

fn holds(text: &[u8], word: &[u8]) -> bool {
    text.windows(word.len()).any(|part| part == word)
}

/// The bytes `limits` leaves for the layers of a drawing.
#[allow(clippy::cast_precision_loss, reason = "a bound needs no last digit")]
fn bytes_of(limits: Limits) -> f64 {
    limits.bytes as f64
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::time::Instant;

    use super::*;

    #[test]
    fn a_drawing_that_does_not_end_is_given_up() {
        // Patterns that use patterns, each ten times: the library itself does not end with these.
        let mut defs = String::from(r#"<pattern id="p0" width="1" height="1"><path/></pattern>"#);
        for step in 1..14 {
            let uses = format!(r#"<rect width="1" height="1" fill="url(#p{})"/>"#, step - 1);
            let uses = uses.repeat(10);
            let _ = write!(
                defs,
                r#"<pattern id="p{step}" width="9" height="9">{uses}</pattern>"#
            );
        }
        let endless = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"><defs>{defs}</defs>
            <rect width="9" height="9" fill="url(#p13)"/></svg>"#
        );
        let plain = br#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"/>"#;
        let read =
            |latest, bytes: &[u8]| read_until(latest, bytes, Limits::PREVIEW, &CancelToken::new());
        let started = Instant::now();
        for lost in 1..=MOST_LOST {
            assert!(read(LATEST, plain).is_ok());
            let given_up = read(Duration::from_millis(500), endless.as_bytes());
            assert_eq!(given_up, Err(Refused::TooLarge));
            assert_eq!(LOST.load(Ordering::Relaxed), lost);
        }
        // Enough of them run on.
        assert_eq!(read(LATEST, plain), Err(Refused::TooLarge));
        assert!(started.elapsed() < LATEST);
    }
}
