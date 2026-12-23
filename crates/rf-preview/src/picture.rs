//! The pixels of a picture.

use std::io::Cursor;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder as _, ImageError, ImageReader, RgbaImage};
use rf_platform::pictures::{self, Bounds, SystemPicture};
use rf_vfs::CancelToken;

use crate::{Limits, PictureKind, Pixels, Refused, checkpoint, drawing, guarded, layered};

/// A picture as it shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// Its pixels, turned as the file says to show them.
    pub pixels: Pixels,
    /// The size it has, turned as it shows. The pixels have this size too, unless fewer were asked
    /// for ([`read_small`]) or it is a drawing, which has no pixels of its own: a small one is drawn
    /// larger.
    pub width: u32,
    pub height: u32,
}

/// Reads the picture `bytes` hold, called one of `kind`, within `limits`. What the bytes begin with
/// counts more than the name.
pub fn read(
    bytes: &[u8],
    kind: PictureKind,
    limits: Limits,
    cancel: &CancelToken,
) -> Result<Picture, Refused> {
    read_to(bytes, kind, limits, None, cancel)
}

/// [`read`] with a long side of `side` pixels at most: a larger picture is made smaller, which is
/// quicker than to do so afterwards.
pub fn read_small(
    bytes: &[u8],
    kind: PictureKind,
    limits: Limits,
    side: u32,
    cancel: &CancelToken,
) -> Result<Picture, Refused> {
    read_to(bytes, kind, limits, Some(side.max(1)), cancel)
}

fn read_to(
    bytes: &[u8],
    kind: PictureKind,
    limits: Limits,
    side: Option<u32>,
    cancel: &CancelToken,
) -> Result<Picture, Refused> {
    checkpoint(cancel)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limits.file {
        return Err(Refused::TooLarge);
    }
    let picture = guarded(|| match kind.inside(bytes) {
        PictureKind::Svg => {
            drawing::read(bytes, limits, cancel).and_then(|picture| shrunk(picture, side))
        }
        PictureKind::Psd => {
            layered::read(bytes, limits, cancel).and_then(|picture| shrunk(picture, side))
        }
        PictureKind::System => by_the_system(bytes, limits, side),
        kind => decoded(bytes, kind, limits, side, cancel),
    })
    .unwrap_or(Err(Refused::Broken))?;
    checkpoint(cancel)?;
    Ok(picture)
}

/// `picture` with a long side of `side` at most.
fn shrunk(picture: Picture, side: Option<u32>) -> Result<Picture, Refused> {
    let Some(side) = side else {
        return Ok(picture);
    };
    let Pixels {
        width,
        height,
        rgba,
    } = picture.pixels;
    let image = RgbaImage::from_raw(width, height, rgba).ok_or(Refused::Broken)?;
    let image = within(DynamicImage::ImageRgba8(image), side);
    Ok(Picture {
        pixels: pixels_of(image),
        ..picture
    })
}

fn within(image: DynamicImage, side: u32) -> DynamicImage {
    if image.width().max(image.height()) > side {
        image.thumbnail(side, side)
    } else {
        image
    }
}

fn pixels_of(image: DynamicImage) -> Pixels {
    Pixels {
        width: image.width(),
        height: image.height(),
        rgba: image.into_rgba8().into_raw(),
    }
}

/// A picture the `image` crate reads.
fn decoded(
    bytes: &[u8],
    kind: PictureKind,
    limits: Limits,
    side: Option<u32>,
    cancel: &CancelToken,
) -> Result<Picture, Refused> {
    let format = kind.format().ok_or(Refused::Broken)?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(decoder_limits(limits));
    let mut decoder = reader.into_decoder().map_err(|error| refusal(&error))?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return Err(Refused::Broken);
    }
    // The pixels are the decoder's largest allocation: refused before it is made.
    if !limits.hold(width, height) || decoder.total_bytes() > limits.bytes {
        return Err(Refused::TooLarge);
    }
    // A turn that cannot be read is none: the picture shows all the same.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).map_err(|error| refusal(&error))?;
    checkpoint(cancel)?;
    // Shrunk before it is turned: a turn by a quarter copies the picture, and the bound is the same
    // on both sides, so the result is the same.
    if let Some(side) = side {
        image = within(image, side);
        checkpoint(cancel)?;
    }
    Ok(turned(image, (width, height), orientation))
}

/// A picture that a codec of the system reads.
fn by_the_system(bytes: &[u8], limits: Limits, side: Option<u32>) -> Result<Picture, Refused> {
    let bounds = Bounds {
        side: limits.side,
        pixels: limits.pixels.min(limits.bytes / 4),
        shown: side,
    };
    match pictures::read(bytes, bounds) {
        SystemPicture::Made(made) => {
            let image = RgbaImage::from_raw(made.width, made.height, made.rgba)
                .map(DynamicImage::ImageRgba8)
                .ok_or(Refused::Broken)?;
            let orientation =
                Orientation::from_exif(made.turn).unwrap_or(Orientation::NoTransforms);
            Ok(turned(image, made.whole, orientation))
        }
        SystemPicture::NoCodec => Err(Refused::NoCodec),
        SystemPicture::TooLarge => Err(Refused::TooLarge),
        SystemPicture::Broken => Err(Refused::Broken),
    }
}

/// `image`, all or a smaller one of a picture of `width` × `height`, turned by `orientation`.
fn turned(
    mut image: DynamicImage,
    (width, height): (u32, u32),
    orientation: Orientation,
) -> Picture {
    image.apply_orientation(orientation);
    let quarter = matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    let (width, height) = if quarter {
        (height, width)
    } else {
        (width, height)
    };
    Picture {
        pixels: pixels_of(image),
        width,
        height,
    }
}

/// What a decoder may take besides its pixels.
const ROOM: u64 = 512 * 1024 * 1024;

/// `limits` as the `image` crate's decoders take them.
pub(crate) fn decoder_limits(limits: Limits) -> image::Limits {
    let mut bounds = image::Limits::default();
    bounds.max_image_width = Some(limits.side);
    bounds.max_image_height = Some(limits.side);
    bounds.max_alloc = Some(limits.bytes.max(ROOM));
    bounds
}

/// Why `error` refused a picture: a limit it met, or anything else.
fn refusal(error: &ImageError) -> Refused {
    match error {
        ImageError::Limits(_) => Refused::TooLarge,
        _ => Refused::Broken,
    }
}
