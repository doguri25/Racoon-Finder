//! Drawings (SVG), turned into pixels.
//!
//! A drawing is a program of a kind, and often comes from the web. It reads nothing outside itself:
//! a picture it names by a path or an address is left out, and one it carries counts against the
//! bounds. A packed one (`svgz`) is unpacked up to a bound.
//!
//! What it takes nobody knows, so the app has it read by a program of its own
//! ([`apart`](crate::apart)), whatever becomes of that. Most of what is too much is found out before,
//! which is quicker: what reading it takes ([`weight`]), and what painting it takes ([`cost`]). One
//! that takes too much to paint is drawn smaller, and not at all when that does not help.

use std::io::{Cursor, Read as _};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use image::ImageReader;
use resvg::tiny_skia::{self, Size};
use resvg::usvg::roxmltree::Document;
use resvg::usvg::{ImageHrefResolver, Options, Tree, fontdb};
use rf_vfs::CancelToken;
use serde::{Deserialize, Serialize};

use crate::apart::{Bounds, Gone, Work, once};
use crate::picture::decoder_limits;
use crate::weight::Weight;
use crate::{Limits, Picture, PictureKind, Pixels, Refused, cost, guarded, weight};

/// The longest text of a drawing: past it, reading alone takes seconds.
const LONGEST: u64 = 32 * 1024 * 1024;
/// The most bytes of work reading a drawing may be told to take: past it, it takes longer than
/// anyone waits.
const READING: f64 = 1e10;
/// The long side of a drawing's pixels: a smaller one is drawn as large as this, since it has no
/// pixels to lose, and a larger one no larger than `LARGE`.
const SMALL: u32 = 1024;
const LARGE: u32 = 4096;
/// The least long side a drawing that takes much is drawn at.
const LEAST: f32 = 256.0;
/// The most pixels painting may touch: some seconds.
const WORK: f64 = 1.5e9;
/// How deep a drawing may be inside others.
const NESTED: u32 = 2;
/// How long a drawing may take that somebody waits for, and one that is made into a file.
const LATEST: Duration = Duration::from_secs(15);
const LATEST_MADE: Duration = Duration::from_secs(60);
/// The memory the program that reads a drawing may take beside what the drawing holds, which is told
/// before and not quite right.
const ROOM: u64 = 256 * 1024 * 1024;

/// The system's fonts, looked for once, when the first drawing with words in it comes.
pub static FONTS: LazyLock<Arc<fontdb::Database>> = LazyLock::new(|| {
    let begun = Instant::now();
    let mut fonts = fontdb::Database::new();
    fonts.load_system_fonts();
    let _ = FOUND_IN.set(begun.elapsed());
    Arc::new(fonts)
});
static FOUND_IN: OnceLock<Duration> = OnceLock::new();

/// How long it took to find [`FONTS`], if that was done yet: with a slow disk that is ten seconds
/// after the PC was started, which nobody who reads a file can help.
pub fn finding_fonts() -> Duration {
    FOUND_IN.get().copied().unwrap_or_default()
}

pub fn read(bytes: &[u8], limits: Limits, cancel: &CancelToken) -> Result<Picture, Refused> {
    drawn(bytes, limits, (SMALL, LARGE), LATEST, cancel)
}

/// Reads the picture `bytes` hold as [`read`](crate::read) does, but a drawing with a long side of
/// `sides.0` pixels at least and `sides.1` at most: as many as it is to be printed with, or shown large.
/// One that takes too much gets fewer.
pub fn draw(
    bytes: &[u8],
    kind: PictureKind,
    limits: Limits,
    sides: (u32, u32),
    cancel: &CancelToken,
) -> Result<Picture, Refused> {
    if kind.inside(bytes) == PictureKind::Svg {
        drawn(bytes, limits, sides, LATEST_MADE, cancel)
    } else {
        crate::read(bytes, kind, limits, cancel)
    }
}

fn drawn(
    bytes: &[u8],
    limits: Limits,
    sides: (u32, u32),
    latest: Duration,
    cancel: &CancelToken,
) -> Result<Picture, Refused> {
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > LONGEST {
        return Err(Refused::TooLarge);
    }
    let bounds = Bounds {
        latest,
        memory: limits.bytes.saturating_mul(2).saturating_add(ROOM),
    };
    match once::<Answer>(Work::Drawing(limits, sides), bytes.to_vec(), bounds, cancel) {
        Ok((Ok(told), rgba)) => Ok(Picture {
            pixels: Pixels::sized(told.drawn, rgba).ok_or(Refused::Broken)?,
            width: told.own.0,
            height: told.own.1,
        }),
        Ok((Err(why), _)) => Err(why),
        Err(Gone::Stopped) => Err(Refused::Stopped),
        Err(Gone::Missing) => Err(Refused::Broken),
        Err(Gone::Late | Gone::Ended) => Err(Refused::TooLarge),
    }
}

type Answer = Result<Told, Refused>;

/// What the program that reads tells; the pixels come with it.
#[derive(Serialize, Deserialize)]
pub(crate) struct Told {
    /// How many pixels wide and high it is drawn, and how large it says it is.
    drawn: (u32, u32),
    own: (u32, u32),
}

/// Draws what is in `bytes`, in the program that reads.
pub(crate) fn serve(bytes: &[u8], limits: Limits, sides: (u32, u32)) -> (Answer, Vec<u8>) {
    match guarded(|| paint(bytes, limits, sides)).unwrap_or(Err(Refused::Broken)) {
        Ok(Picture {
            pixels,
            width,
            height,
        }) => {
            let told = Told {
                drawn: (pixels.width, pixels.height),
                own: (width, height),
            };
            (Ok(told), pixels.rgba)
        }
        Err(why) => (Err(why), Vec::new()),
    }
}

fn paint(bytes: &[u8], limits: Limits, (small, large): (u32, u32)) -> Result<Picture, Refused> {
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
    let tree = tree_of(text, limits)?;

    let size = tree.size();
    let long = size.width().max(size.height());
    let small = f32_of(small.min(large));
    let mut side = long.clamp(small, f32_of(large));
    let drawn = loop {
        let scale = side / long;
        let (across, down) = (size.width() * scale, size.height() * scale);
        let drawn = Size::from_wh(across.round().max(1.0), down.round().max(1.0));
        let drawn = drawn.ok_or(Refused::Broken)?.to_int_size();
        let budget = cost::Budget {
            held: bytes_of(limits),
            work: WORK,
        };
        let canvas = (drawn.width(), drawn.height());
        if limits.hold(canvas.0, canvas.1) && cost::check(&tree, scale, canvas, budget).is_ok() {
            break drawn;
        }
        side /= 2.0;
        if side < LEAST.min(small) {
            return Err(Refused::TooLarge);
        }
    };
    let mut canvas =
        tiny_skia::Pixmap::new(drawn.width(), drawn.height()).ok_or(Refused::TooLarge)?;
    // To the edges: a size of whole pixels is seldom quite the drawing's own.
    let own = size.to_int_size();
    let fit = |drawn: u32, own: f32| f32_of(drawn) / own;
    let (across, down) = (
        fit(drawn.width(), size.width()),
        fit(drawn.height(), size.height()),
    );
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(across, down),
        &mut canvas.as_mut(),
    );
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

/// The drawing `text`, read when that keeps to the bounds.
fn tree_of(text: &[u8], limits: Limits) -> Result<Tree, Refused> {
    // Not packed any more: the library would unpack one that is packed twice, to any size.
    let text = std::str::from_utf8(text).map_err(|_| Refused::Broken)?;
    let xml = weight::parse(text)?;
    let weight = weighed(&xml, limits, 0.0)?;
    let options = options(weight.words, limits);
    Tree::from_xmltree(&xml, &options).map_err(|_| Refused::Broken)
}

/// What the drawing `xml` takes to read when that keeps to the bounds, with `held` bytes held by
/// others.
fn weighed(xml: &Document<'_>, limits: Limits, held: f64) -> Result<Weight, Refused> {
    let weight = weight::weigh(xml)?;
    // Written so that a number that is none is over too.
    if held + weight.held <= bytes_of(limits) && weight.work <= READING {
        Ok(weight)
    } else {
        Err(Refused::TooLarge)
    }
}

/// How a drawing is read, with the fonts when there are `words` in it.
fn options(words: bool, limits: Limits) -> Options<'static> {
    let mut options = Options::default();
    if words {
        options.fontdb = Arc::clone(&FONTS);
    }
    // The pixels of the pictures it carries, all together, and what the drawings among them hold.
    let used = AtomicU64::new(0);
    let held = Mutex::new(0.0);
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
            if !matches!(mime, "image/svg+xml" | "text/plain") {
                return None;
            }
            // Text, so not a packed one, which could be any size.
            let xml = weight::parse(std::str::from_utf8(&data).ok()?).ok()?;
            {
                let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
                *held += weighed(&xml, limits, *held).ok()?.held;
            }
            drop(xml);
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

#[allow(clippy::cast_precision_loss, reason = "a canvas has few pixels")]
fn f32_of(pixels: u32) -> f32 {
    pixels as f32
}

/// The bytes `limits` leaves for the layers of a drawing.
#[allow(clippy::cast_precision_loss, reason = "a bound needs no last digit")]
fn bytes_of(limits: Limits) -> f64 {
    limits.bytes as f64
}
