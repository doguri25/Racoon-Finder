//! Pictures with fewer bytes that look as good as those allow.
//!
//! A photo loses what the eye misses least: first some of its quality, then pixels. A PNG is mostly
//! something drawn, which looks bad as a photo does then: it gets a palette. One that is a photo after all
//! becomes a JPEG, unless something shows through it.

use std::io::Cursor;

use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder as _, ImageDecoder as _, ImageFormat};

use crate::encode::{self, Palette, With};
use crate::pages::Pages;
use crate::picture::{self, LIMITS, Photo};
use crate::work::Work;
use crate::{Made, NotMade, PictureFormat, whole};

/// The qualities that are tried, the best first, when a size is given and when it is not. Below the last
/// a photo with fewer pixels looks better.
const GIVEN: [u8; 7] = [90, 85, 80, 75, 70, 65, 60];
const FREE: [u8; 4] = [82, 78, 74, 70];
/// The one of a picture that gets fewer pixels.
const FAIR: u8 = 75;
/// The shortest long side that a picture is made with, when a size is given and when it is not.
const LEAST_GIVEN: u32 = 64;
const LEAST_FREE: u32 = 2560;
/// How good a palette has to be, from 0 to 100, so that nobody sees it; and for a picture that something
/// shows through, which has no other way, when no size is given.
const UNSEEN: u8 = 85;
const FAIR_COLORS: u8 = 60;
/// The most pixels that a palette is looked for: it takes seconds for more, which are a photo.
const DRAWN: usize = 40_000_000;
/// How often fewer pixels are tried.
const TRIES: u32 = 16;

/// What it is to come to.
#[derive(Clone, Copy)]
struct Goal {
    /// The most bytes.
    most: usize,
    /// Whether somebody asked for that many, and wants it whatever it looks like.
    is_given: bool,
}

impl Goal {
    fn least_side(self) -> u32 {
        if self.is_given {
            LEAST_GIVEN
        } else {
            LEAST_FREE
        }
    }
}

/// The picture of `work` with `at_most` bytes; with clearly fewer when no number is given.
pub(crate) fn make(work: &mut Work<'_>, at_most: Option<u64>) -> Result<Vec<Made>, NotMade> {
    let mut bytes = whole::bytes(work, 0, LIMITS.file)?;
    let given = at_most.map(|most| usize::try_from(most).unwrap_or(usize::MAX));
    if given.is_some_and(|most| bytes.len() <= most) {
        return Err(NotMade::NotSmaller);
    }
    let goal = Goal {
        most: given.unwrap_or(bytes.len() / 4 * 3),
        is_given: given.is_some(),
    };
    (work.tell)(0.1);
    let pages = Pages::of(&bytes, work.source());
    pages.turn_to(&mut bytes, 0);
    let photo = picture::read(&bytes, work.source(), work.kind, None, work.cancel)?;
    // It would stand still, or lose its other pages.
    if moves(&bytes) == Some(true) || pages.are_more() {
        return Err(NotMade::NotSmaller);
    }
    let own = picture::format_of(&bytes);
    let is_drawn = matches!(
        image::guess_format(&bytes),
        Ok(ImageFormat::Png
            | ImageFormat::Gif
            | ImageFormat::Bmp
            | ImageFormat::Ico
            | ImageFormat::Tiff)
    );
    drop(bytes);
    (work.tell)(0.3);
    let (made, format) = match own {
        Some(format @ (PictureFormat::Jpeg | PictureFormat::WebP)) => {
            (lossy(work, &photo, format, goal)?, format)
        }
        _ if is_drawn => drawn(work, &photo, goal)?,
        _ if encode::is_opaque(&photo.pixels) => {
            let format = PictureFormat::Jpeg;
            (lossy(work, &photo, format, goal)?, format)
        }
        _ => drawn(work, &photo, goal)?,
    };
    picture::keep(work, &made, format)
}

/// Whether the picture in `bytes` is an animation.
pub(crate) fn moves(bytes: &[u8]) -> Option<bool> {
    let from = Cursor::new(bytes);
    Some(match image::guess_format(bytes).ok()? {
        ImageFormat::Gif => {
            let decoder = GifDecoder::new(from).ok()?;
            let (width, height) = decoder.dimensions();
            // One that is too large is not read at all.
            if u64::from(width) * u64::from(height) > LIMITS.pixels {
                return None;
            }
            decoder.into_frames().take(2).flatten().count() > 1
        }
        ImageFormat::Png => PngDecoder::new(from).ok()?.is_apng().ok()?,
        ImageFormat::WebP => WebPDecoder::new(from).ok()?.has_animation(),
        _ => false,
    })
}

/// `photo` as a `format` that loses something.
fn lossy(
    work: &mut Work<'_>,
    photo: &Photo,
    format: PictureFormat,
    goal: Goal,
) -> Result<Vec<u8>, NotMade> {
    let cancel = work.cancel;
    let write = |quality: u8, side: u32, most: usize| {
        photo.write_within(side, cancel, |pixels, with| {
            let with = With { most, ..with };
            match format {
                PictureFormat::WebP => encode::webp(pixels, quality, with),
                _ => encode::jpeg(pixels, quality, with),
            }
        })
    };
    let qualities = if goal.is_given { &GIVEN[..] } else { &FREE };
    // The better one is the longer.
    let (mut from, mut to) = (0, qualities.len());
    let mut best = None;
    while from < to {
        let middle = usize::midpoint(from, to);
        match write(qualities[middle], u32::MAX, goal.most) {
            Ok(bytes) => {
                best = Some(bytes);
                to = middle;
            }
            Err(NotMade::NotSmaller) => from = middle + 1,
            Err(why) => return Err(why),
        }
        (work.tell)(0.5);
    }
    if let Some(best) = best {
        return Ok(best);
    }
    fewer(work, photo, goal, |side| write(FAIR, side, usize::MAX))
}

/// What `write` writes with the longest side whose file has few enough bytes.
fn fewer(
    work: &mut Work<'_>,
    photo: &Photo,
    goal: Goal,
    write: impl Fn(u32) -> Result<Vec<u8>, NotMade>,
) -> Result<Vec<u8>, NotMade> {
    let mut side = photo.pixels.width.max(photo.pixels.height);
    let mut length = write(side)?.len();
    for _ in 0..TRIES {
        (work.tell)(0.7);
        side = next_side(side, length, goal.most);
        if side < goal.least_side() {
            break;
        }
        let bytes = write(side)?;
        if bytes.len() <= goal.most {
            return Ok(bytes);
        }
        length = bytes.len();
    }
    Err(NotMade::NotSmaller)
}

/// The side to try after `side`, with which there were `length` bytes where `most` may be: the bytes go
/// with the pixels, but not quite.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "it is a guess, between 0 and the side"
)]
fn next_side(side: u32, length: usize, most: usize) -> u32 {
    let part = (most as f64 / length.max(1) as f64).sqrt() * 0.98;
    (f64::from(side) * part.clamp(0.05, 0.97)) as u32
}

/// `photo`, which is drawn most likely.
fn drawn(
    work: &mut Work<'_>,
    photo: &Photo,
    goal: Goal,
) -> Result<(Vec<u8>, PictureFormat), NotMade> {
    let cancel = work.cancel;
    let png = |palette: Palette, most: usize| {
        photo.write(cancel, |_, with| palette.png(With { most, ..with }))
    };
    let is_opaque = encode::is_opaque(&photo.pixels);
    let near = || {
        let is_small = photo.pixels.rgba.len() / 4 <= DRAWN;
        is_small.then(|| Palette::near(&photo.pixels, UNSEEN, cancel))?
    };
    if let Some(palette) = Palette::exact(&photo.pixels).or_else(near) {
        match png(palette, goal.most) {
            Err(NotMade::NotSmaller) => {}
            made => return Ok((made?, PictureFormat::Png)),
        }
    }
    (work.tell)(0.5);
    if is_opaque {
        let format = PictureFormat::Jpeg;
        return Ok((lossy(work, photo, format, goal)?, format));
    }
    let least = if goal.is_given { 0 } else { FAIR_COLORS };
    let made = fewer(work, photo, goal, |side| {
        photo.write_within(side, cancel, |pixels, with| {
            let palette = Palette::exact(pixels).or_else(|| Palette::near(pixels, least, cancel));
            palette.ok_or(NotMade::NotSmaller)?.png(with)
        })
    })?;
    Ok((made, PictureFormat::Png))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_animation_is_not_unpacked_beyond_the_limit() {
        let gif = |side: u16| {
            let mut gif = b"GIF89a".to_vec();
            gif.extend([side.to_le_bytes(), side.to_le_bytes()].concat());
            // Two colors for all, and two frames of one pixel.
            gif.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
            for _ in 0..2 {
                gif.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 1, 0]);
            }
            gif.push(0x3b);
            gif
        };
        assert_eq!(moves(&gif(20)), Some(true));
        assert_eq!(moves(&gif(15_000)), None);
    }

    #[test]
    fn the_next_side_is_always_shorter() {
        assert_eq!(next_side(1000, 100, 25), 490);
        assert_eq!(next_side(1000, 100, 100), 970);
        assert_eq!(next_side(1000, 100, 1000), 970);
        assert_eq!(next_side(1000, usize::MAX, 0), 50);
        assert_eq!(next_side(0, 0, 0), 0);
    }
}
