//! Photos in the colors of a printer: how much there is of each of four inks, with a profile that says how
//! these look on paper.
//!
//! `image` reckons red, green and blue from the inks without asking the profile, and paper is not as
//! bright as that. So they are read here once more, by the same libraries, as the inks they are.

use std::io::Cursor;
use std::sync::Arc;

use image::metadata::Orientation;
use image::{DynamicImage, ImageFormat, RgbaImage};
use moxcms::Transform8BitExecutor as Transform;
use rf_preview::{Pixels, guarded};
use rf_vfs::CancelToken;
use tiff::ColorType;
use tiff::decoder::{Decoder, DecodingResult};
use tiff::tags::Tag;
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::picture::{LIMITS, turn_of};
use crate::whole::going;
use crate::{NotMade, color};

/// A photo as it is printed.
struct Printed {
    size: (u32, u32),
    /// How much there is of each ink, from 0 to 255, four for each pixel.
    inks: Vec<u8>,
    /// How they look on a screen.
    look: Arc<Transform>,
}

/// The photo in `bytes` as it shows, upright and in the colors of sRGB; `None` when it is no such one, or
/// has no profile that says how its inks look.
pub(crate) fn read(bytes: &[u8], cancel: &CancelToken) -> Result<Option<Pixels>, NotMade> {
    let read = match image::guess_format(bytes) {
        Ok(ImageFormat::Jpeg) => of_jpeg,
        Ok(ImageFormat::Tiff) => of_tiff,
        _ => return Ok(None),
    };
    let printed = guarded(|| read(bytes)).ok_or(NotMade::Broken)??;
    going(cancel)?;
    let Some(Printed { size, inks, look }) = printed else {
        return Ok(None);
    };
    // The place of the inks is taken by the colors: there is no room for both.
    let mut rgba = inks;
    let row = size.0 as usize * 4;
    let mut inks = vec![0; row];
    for row in rgba.chunks_exact_mut(row.max(1)) {
        inks.copy_from_slice(row);
        look.transform(&inks, row).map_err(|_| NotMade::Broken)?;
        // Nothing shows through paper.
        row.iter_mut().skip(3).step_by(4).for_each(|it| *it = 255);
    }
    going(cancel)?;
    let image = RgbaImage::from_raw(size.0, size.1, rgba).ok_or(NotMade::Broken)?;
    let mut image = DynamicImage::ImageRgba8(image);
    image.apply_orientation(turn_of(bytes).unwrap_or(Orientation::NoTransforms));
    let image = image.into_rgba8();
    Ok(Some(Pixels {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    }))
}

/// How many bytes the numbers of a picture of `size` take, `each` for a pixel.
fn bytes_of(size: (u32, u32), each: u64) -> Result<usize, NotMade> {
    let pixels = u64::from(size.0) * u64::from(size.1);
    if pixels > LIMITS.pixels || pixels * each > LIMITS.bytes {
        return Err(NotMade::TooLarge);
    }
    usize::try_from(pixels * each).map_err(|_| NotMade::TooLarge)
}

fn of_jpeg(bytes: &[u8]) -> Result<Option<Printed>, NotMade> {
    let options = DecoderOptions::default()
        .set_strict_mode(false)
        .set_max_width(usize::MAX)
        .set_max_height(usize::MAX);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    // Who reads it the plain way says what is wrong with it.
    if decoder.decode_headers().is_err() {
        return Ok(None);
    }
    let Some(kept @ (ColorSpace::CMYK | ColorSpace::YCCK)) = decoder.input_colorspace() else {
        return Ok(None);
    };
    let look = decoder.icc_profile().and_then(|it| color::of_inks(&it));
    let (Some(look), Some((width, height))) = (look, decoder.dimensions()) else {
        return Ok(None);
    };
    let side = |side| u32::try_from(side).map_err(|_| NotMade::TooLarge);
    let size = (side(width)?, side(height)?);
    let mut inks = vec![0; bytes_of(size, 4)?];
    decoder.set_options(options.jpeg_set_out_colorspace(kept));
    decoder
        .decode_into(&mut inks)
        .map_err(|_| NotMade::Broken)?;
    for pixel in inks.as_chunks_mut::<4>().0 {
        let [first, second, third, black] = *pixel;
        let [cyan, magenta, yellow] = if kept == ColorSpace::YCCK {
            plain(first, second, third)
        } else {
            [255 - first, 255 - second, 255 - third]
        };
        // What is kept is how much of the paper each leaves free.
        *pixel = [cyan, magenta, yellow, 255 - black];
    }
    Ok(Some(Printed { size, inks, look }))
}

/// The three numbers that `light` and the two colors beside it stand for in a JPEG.
fn plain(light: u8, blue: u8, red: u8) -> [u8; 3] {
    // In parts of 65 536.
    let light = i32::from(light) << 16;
    let (blue, red) = (i32::from(blue) - 128, i32::from(red) - 128);
    let parts = [
        light + 91_881 * red,
        light - 22_554 * blue - 46_802 * red,
        light + 116_130 * blue,
    ];
    parts.map(|part| {
        let part = (part + (1 << 15)) >> 16;
        u8::try_from(part.clamp(0, 255)).unwrap_or(u8::MAX)
    })
}

fn of_tiff(bytes: &[u8]) -> Result<Option<Printed>, NotMade> {
    let Ok(mut decoder) = Decoder::new(Cursor::new(bytes)) else {
        return Ok(None);
    };
    let Ok(ColorType::CMYK(bits @ (8 | 16))) = decoder.colortype() else {
        return Ok(None);
    };
    let look = decoder.get_tag_u8_vec(Tag::IccProfile).ok();
    let look = look.and_then(|it| color::of_inks(&it));
    let (Some(look), Ok(size)) = (look, decoder.dimensions()) else {
        return Ok(None);
    };
    let count = bytes_of(size, 4)?;
    let mut limits = tiff::decoder::Limits::default();
    limits.decoding_buffer_size = bytes_of(size, u64::from(bits / 2))?;
    limits.intermediate_buffer_size = limits.decoding_buffer_size.max(1024 * 1024);
    let mut decoder = decoder.with_limits(limits);
    // Each ink by itself, one after the other, is a way that nobody reads here.
    if decoder.image_buffer_layout().is_ok_and(|it| it.planes > 1) {
        return Ok(None);
    }
    let inks = match decoder.read_image() {
        Ok(DecodingResult::U8(inks)) => inks,
        Ok(DecodingResult::U16(inks)) => {
            let inks = inks.into_iter().map(|ink| ink.to_be_bytes()[0]);
            inks.collect()
        }
        _ => return Err(NotMade::Broken),
    };
    // One that ends too soon has fewer.
    if inks.len() != count {
        return Err(NotMade::Broken);
    }
    Ok(Some(Printed { size, inks, look }))
}
