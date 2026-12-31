//! Pictures and drawings, made into pictures of another format or of another size.
//!
//! What is made shows as the picture did, whoever shows it: it is turned upright, and its colors are those
//! of sRGB ([`color`](crate::color)). What the camera wrote goes with it ([`camera`](crate::camera)).

use std::borrow::Cow;
use std::io::{Cursor, Write as _};
use std::path::Path;

use image::metadata::Orientation;
use image::{ImageDecoder as _, ImageFormat, ImageReader};
use rf_platform::thumbs::fit_within;
use rf_preview::{Limits, PictureKind, Pixels, Refused};
use rf_vfs::CancelToken;

use crate::encode::{self, With};
use crate::pages::Pages;
use crate::work::Work;
use crate::{Kind, Made, NotMade, PictureFormat, What, camera, color, ink, jpeg, smaller, whole};

const MIB: u64 = 1024 * 1024;

/// The largest picture that is read: one of 200 megapixels, as phones take them.
pub(crate) const LIMITS: Limits = Limits {
    file: 512 * MIB,
    side: 65_535,
    pixels: 205_000_000,
    bytes: 1024 * MIB,
};
/// What reading a drawing may take, which another program does.
const DRAWN: Limits = Limits {
    file: 32 * MIB,
    side: LARGEST,
    pixels: 64_000_000,
    bytes: 512 * MIB,
};
/// How many pixels the long side of a drawing gets: a small one more than it says, since it has none to
/// lose.
const SMALLEST: u32 = 2000;
const LARGEST: u32 = 8000;

/// Why nothing is made of a file that is not read.
pub(crate) fn unread(why: Refused) -> NotMade {
    match why {
        Refused::TooLarge => NotMade::TooLarge,
        Refused::Broken => NotMade::Broken,
        Refused::NoCodec => NotMade::NoCodec,
        Refused::Stopped => NotMade::Cancelled,
    }
}

/// The kind that a file of `format` is of, and how its name ends.
fn as_a_file(format: PictureFormat) -> (PictureKind, &'static str) {
    match format {
        PictureFormat::Jpeg => (PictureKind::Jpeg, ".jpg"),
        PictureFormat::Png => (PictureKind::Png, ".png"),
        PictureFormat::WebP => (PictureKind::WebP, ".webp"),
    }
}

/// The format that the picture in `bytes` has, when it is one of these.
pub(crate) fn format_of(bytes: &[u8]) -> Option<PictureFormat> {
    match image::guess_format(bytes).ok()? {
        ImageFormat::Jpeg => Some(PictureFormat::Jpeg),
        ImageFormat::Png => Some(PictureFormat::Png),
        ImageFormat::WebP => Some(PictureFormat::WebP),
        _ => None,
    }
}

pub(crate) fn make(work: &mut Work<'_>) -> Result<Vec<Made>, NotMade> {
    match (work.what, work.kind) {
        (What::Pictures { format, long_side }, _) => converted(work, *format, *long_side),
        (What::Smaller { at_most }, Kind::Picture) => smaller::make(work, *at_most),
        _ => Err(NotMade::Nothing),
    }
}

/// The picture of `work` in `format`, with a long side of `long_side` pixels at most.
fn converted(
    work: &mut Work<'_>,
    format: PictureFormat,
    long_side: Option<u32>,
) -> Result<Vec<Made>, NotMade> {
    let mut bytes = whole::bytes(work, 0, LIMITS.file)?;
    (work.tell)(0.1);
    let pages = Pages::of(&bytes, work.source());
    pages.turn_to(&mut bytes, 0);
    // It shows the first page, or the first picture of an animation. This is asked before there are other
    // pixels in memory.
    let lacks_some = pages.are_more() || smaller::moves(&bytes) == Some(true);
    let photo = read(&bytes, work.source(), work.kind, long_side, work.cancel)?;
    (work.tell)(0.6);
    let is_in_place = photo.is_as_it_was
        && format_of(&bytes) == Some(format)
        && turn_of(&bytes) == Some(Orientation::NoTransforms)
        // One in the colors of a printer is what many programs do not show.
        && (format != PictureFormat::Jpeg || jpeg::parts(&bytes).is_some());
    let made = if is_in_place {
        // Nothing is to be done, and written anew it would lose a little.
        bytes
    } else {
        drop(bytes);
        photo.write(work.cancel, |pixels, with| {
            encode::encoded(pixels, format, with)
        })?
    };
    let mut made = keep(work, &made, format)?;
    for made in &mut made {
        made.is_partial = lacks_some && !is_in_place;
    }
    Ok(made)
}

/// The file of `pixels` in `format`. What shows through is white in a format without that.
pub(crate) fn encoded(
    pixels: &Pixels,
    format: PictureFormat,
    cancel: &CancelToken,
) -> Result<Vec<u8>, NotMade> {
    let with = With {
        camera: None,
        most: usize::MAX,
        cancel,
    };
    encode::encoded(pixels, format, with)
}

/// Writes the picture `bytes` of `work`, which are of `format`, and gives it its name: its own when that
/// says the format already.
pub(crate) fn keep(
    work: &mut Work<'_>,
    bytes: &[u8],
    format: PictureFormat,
) -> Result<Vec<Made>, NotMade> {
    let own = work.source().file_name().unwrap_or_default();
    let (kind, end) = as_a_file(format);
    let name = if PictureKind::of_name(own) == Some(kind) {
        own.to_owned()
    } else {
        work.named(end)
    };
    whole::one(work, name, |file| Ok(file.write_all(bytes)?))
}

/// A picture as it shows: upright, and in the colors of sRGB.
pub(crate) struct Photo {
    pub pixels: Pixels,
    /// What the camera wrote, as far as it goes with another file.
    camera: Option<Vec<u8>>,
    /// Whether these are all the pixels of the file, with the colors they have there.
    is_as_it_was: bool,
}

/// Reads the picture or drawing in `bytes`, which are those of the file at `source`, with a long side of
/// `long_side` pixels at most.
pub(crate) fn read(
    bytes: &[u8],
    source: &Path,
    kind: Kind,
    long_side: Option<u32>,
    cancel: &CancelToken,
) -> Result<Photo, NotMade> {
    let name = source.file_name().unwrap_or_default();
    let inside = PictureKind::of_name(name).ok_or(NotMade::Broken)?;
    let most = long_side.unwrap_or(u32::MAX).max(1);
    if kind == Kind::Drawing {
        let sides = (SMALLEST.min(most), LARGEST.min(most));
        let drawn = rf_preview::draw(bytes, inside, DRAWN, sides, cancel).map_err(unread)?;
        return Ok(Photo {
            pixels: shrunk(Cow::Owned(drawn.pixels), most).into_owned(),
            camera: None,
            is_as_it_was: false,
        });
    }
    if jpeg::is_cut_off(bytes) {
        return Err(NotMade::Broken);
    }
    let printed = ink::read(bytes, cancel)?;
    let is_printed = printed.is_some();
    let (pixels, transform) = if let Some(pixels) = printed {
        (pixels, None)
    } else {
        let picture = rf_preview::read(bytes, inside, LIMITS, cancel).map_err(unread)?;
        // A layered file that was saved without the picture its layers make has only a small one, for
        // lists of files. Of others the system may give some pixels more or fewer than it says.
        let size = (picture.pixels.width, picture.pixels.height);
        if bytes.starts_with(b"8BPS") && size != (picture.width, picture.height) {
            return Err(NotMade::Nothing);
        }
        let profile = rf_preview::profile(bytes, inside, LIMITS);
        (
            picture.pixels,
            profile.and_then(|profile| color::to_srgb(&profile)),
        )
    };
    let own = pixels.width.max(pixels.height);
    let mut pixels = shrunk(Cow::Owned(pixels), most).into_owned();
    if let Some(transform) = &transform {
        color::turn(&mut pixels, transform);
    }
    let camera = rf_preview::camera_block(bytes, inside);
    let size = (pixels.width, pixels.height);
    Ok(Photo {
        camera: camera.and_then(|block| camera::anew(&block, size)),
        is_as_it_was: own <= most && transform.is_none() && !is_printed,
        pixels,
    })
}

/// `pixels` with a long side of `most` at most.
fn shrunk(pixels: Cow<'_, Pixels>, most: u32) -> Cow<'_, Pixels> {
    let from = (pixels.width, pixels.height);
    let to = fit_within(from.0, from.1, most);
    if to == from {
        return pixels;
    }
    Cow::Owned(Pixels {
        width: to.0,
        height: to.1,
        rgba: rf_preview::smaller(&pixels.rgba, from, to),
    })
}

impl Photo {
    /// What `write` writes of it.
    pub fn write(
        &self,
        cancel: &CancelToken,
        write: impl FnOnce(&Pixels, With<'_>) -> Result<Vec<u8>, NotMade>,
    ) -> Result<Vec<u8>, NotMade> {
        self.write_within(u32::MAX, cancel, write)
    }

    /// The same, of it with a long side of `side` at most.
    pub fn write_within(
        &self,
        side: u32,
        cancel: &CancelToken,
        write: impl FnOnce(&Pixels, With<'_>) -> Result<Vec<u8>, NotMade>,
    ) -> Result<Vec<u8>, NotMade> {
        let pixels = shrunk(Cow::Borrowed(&self.pixels), side);
        let size = (pixels.width, pixels.height);
        // How large it is stands in there too.
        let camera = self.camera.as_ref();
        let camera = camera.and_then(|block| camera::anew(block, size));
        let with = With {
            camera: camera.as_deref(),
            most: usize::MAX,
            cancel,
        };
        write(&pixels, with)
    }
}

/// How the picture in `bytes` is to be turned to show upright; `None` when nobody knows.
pub(crate) fn turn_of(bytes: &[u8]) -> Option<Orientation> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format();
    let mut decoder = reader.ok()?.into_decoder().ok()?;
    decoder.orientation().ok()
}
