//! Drawings (SVG), turned into pixels.
//!
//! A drawing is a program of a kind, and often comes from the web. It reads nothing outside itself:
//! a picture it names by a path or an address is left out, and one it carries counts against the
//! bounds. A packed one (`svgz`) is unpacked up to a bound.
//!
//! The library goes one call deeper for each element inside another, up to about a thousand, and a
//! stack that overflows ends the program where a panic would not. So a drawing is read on a thread
//! of its own, whose stack is large enough for that, and one inside another only so deep
//! ([`NESTED`]). What reading it takes is told before ([`weight`]), and one that takes too much, or
//! leads back to itself, is refused. So is what painting it takes ([`cost`]): one that takes too much
//! is drawn smaller, and not at all when that does not help. Both tell the memory well and the time
//! only roughly: past [`LATEST`] nobody waits for a drawing any more. Nothing stops such a thread, so
//! while [`MOST_LOST`] of them run, no other drawing is read.

use std::io::{Cursor, Read as _};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use image::ImageReader;
use resvg::tiny_skia::{self, Size};
use resvg::usvg::roxmltree::Document;
use resvg::usvg::{ImageHrefResolver, Options, Tree, fontdb};
use rf_vfs::CancelToken;

use crate::picture::decoder_limits;
use crate::weight::Weight;
use crate::{Limits, Picture, Pixels, Refused, checkpoint, cost, guarded, weight};

/// The longest text of a drawing: past it, reading alone takes seconds.
const LONGEST: u64 = 32 * 1024 * 1024;
/// The most bytes of work reading a drawing may be told to take: past it, it takes longer than
/// anyone waits.
const READING: f64 = 1e10;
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
/// How often a wait looks whether it is still wanted.
const LOOK: Duration = Duration::from_millis(30);
/// How many threads may run on with a drawing nobody waits for, and how long another drawing waits
/// for one of them to end.
const MOST_LOST: u32 = 2;
const PATIENCE: Duration = Duration::from_secs(2);

/// The threads that run on with a drawing nobody waits for.
static LOST: AtomicU32 = AtomicU32::new(0);

/// The system's fonts, looked for once, when the first drawing with words in it comes.
pub static FONTS: LazyLock<Arc<fontdb::Database>> = LazyLock::new(|| {
    let mut fonts = fontdb::Database::new();
    fonts.load_system_fonts();
    Arc::new(fonts)
});

pub fn read(bytes: &[u8], limits: Limits, cancel: &CancelToken) -> Result<Picture, Refused> {
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > LONGEST {
        return Err(Refused::TooLarge);
    }
    let (bytes, within) = (bytes.to_vec(), cancel.clone());
    aside(LATEST, cancel, move || draw(&bytes, limits, &within))
}

/// What `make` makes on a thread with a large stack, unless it takes longer than `latest` or
/// `cancel` stops it: it runs on then, and nobody waits for it.
fn aside<T: Send + 'static>(
    latest: Duration,
    cancel: &CancelToken,
    make: impl FnOnce() -> Result<T, Refused> + Send + 'static,
) -> Result<T, Refused> {
    let started = Instant::now();
    while LOST.load(Ordering::Relaxed) >= MOST_LOST {
        checkpoint(cancel)?;
        if started.elapsed() > PATIENCE {
            return Err(Refused::TooLarge);
        }
        thread::sleep(LOOK);
    }
    // Without room: what is sent is taken, or the sender learns that nobody waits.
    let (tell, hear) = mpsc::sync_channel(0);
    thread::Builder::new()
        .name("drawing".to_owned())
        .stack_size(STACK)
        .spawn(move || {
            let made = guarded(make).unwrap_or(Err(Refused::Broken));
            if tell.send(made).is_err() {
                LOST.fetch_sub(1, Ordering::Relaxed);
            }
        })
        .map_err(|_| Refused::Broken)?;
    let started = Instant::now();
    let given_up = loop {
        match hear.recv_timeout(LOOK) {
            Ok(made) => return made,
            Err(RecvTimeoutError::Disconnected) => return Err(Refused::Broken),
            Err(RecvTimeoutError::Timeout) if cancel.is_cancelled() => break Refused::Stopped,
            Err(RecvTimeoutError::Timeout) if started.elapsed() > latest => {
                break Refused::TooLarge;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    };
    // Before `hear` goes, which is what the thread learns it from.
    LOST.fetch_add(1, Ordering::Relaxed);
    Err(given_up)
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
    let tree = tree_of(text, limits)?;
    checkpoint(cancel)?;

    let size = tree.size();
    let long = size.width().max(size.height());
    let mut side = long.clamp(SMALL, LARGE);
    let drawn = loop {
        checkpoint(cancel)?;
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
        if side < LEAST {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Something that does not end until what is given with it is dropped.
    fn endless() -> (
        mpsc::Sender<()>,
        impl FnOnce() -> Result<(), Refused> + Send,
    ) {
        let (end, ended) = mpsc::channel::<()>();
        (end, move || {
            let _ = ended.recv();
            Ok(())
        })
    }

    #[test]
    fn a_drawing_that_does_not_end_is_given_up() {
        let cancel = CancelToken::new();
        let lost = || LOST.load(Ordering::Relaxed);
        let soon = Duration::from_millis(100);
        assert_eq!(aside(LATEST, &cancel, || Ok(1)), Ok(1));
        let panics = || -> Result<(), Refused> { panic!("a bug of the library's") };
        assert_eq!(aside(LATEST, &cancel, panics), Err(Refused::Broken));

        let (first, never) = endless();
        assert_eq!(aside(soon, &cancel, never), Err(Refused::TooLarge));
        assert_eq!(lost(), 1);
        // One that is stopped is not waited for either.
        let (second, never) = endless();
        let stopped = CancelToken::new();
        let stop = stopped.clone();
        let stopping = thread::spawn(move || {
            thread::sleep(soon);
            stop.cancel();
        });
        let started = Instant::now();
        assert_eq!(aside(LATEST, &stopped, never), Err(Refused::Stopped));
        assert!(started.elapsed() < LATEST / 2);
        stopping.join().expect("a thread");
        assert_eq!(lost(), 2);

        // Enough of them run on: the next waits a while for one to end.
        assert_eq!(aside(LATEST, &cancel, || Ok(1)), Err(Refused::TooLarge));
        assert_eq!(aside(LATEST, &stopped, || Ok(1)), Err(Refused::Stopped));
        let ending = thread::spawn(move || {
            thread::sleep(soon);
            drop(first);
        });
        assert_eq!(aside(LATEST, &cancel, || Ok(1)), Ok(1));
        ending.join().expect("a thread");
        assert_eq!(lost(), 1);
        drop(second);
        while lost() > 0 {
            thread::sleep(LOOK);
        }
    }
}
