//! Pixels written as a file of each format.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{self, Write};

use image::codecs::jpeg::JpegEncoder;
use image::codecs::webp::WebPEncoder;
use image::{ExtendedColorType, GenericImageView, ImageEncoder as _, Rgb};
use imagequant::{Attributes, RGBA};
use png::{BitDepth, ColorType, Compression, Filter, Info};
use rf_preview::Pixels;
use rf_vfs::CancelToken;

use crate::NotMade;

/// The quality of a JPEG: hardly anybody sees what is lost.
const JPEG: u8 = 90;
/// The one of a WEBP that looks as good.
const WEBP: u8 = 85;
/// The longest side of a JPEG, and of a WEBP.
const LONGEST_JPEG: u32 = 65_535;
const LONGEST_WEBP: u32 = webp_lossy::MAX_DIMENSION;
/// The most colors of a palette.
const COLORS: usize = 256;

/// What a file is written with beside its pixels.
#[derive(Clone, Copy)]
pub(crate) struct With<'a> {
    /// What the camera wrote ([`camera`](crate::camera)).
    pub camera: Option<&'a [u8]>,
    /// The most bytes it may have: writing stops there ([`NotMade::NotSmaller`]).
    pub most: usize,
    pub cancel: &'a CancelToken,
}

/// Where a file is written to, until it is too long or not wanted any more.
struct Paper<'a> {
    bytes: Vec<u8>,
    most: usize,
    cancel: &'a CancelToken,
}

impl Write for Paper<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() || self.bytes.len() + bytes.len() > self.most {
            return Err(io::ErrorKind::StorageFull.into());
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What `write` writes, or why it stopped.
fn written<E>(
    with: With<'_>,
    write: impl FnOnce(&mut Paper<'_>) -> Result<(), E>,
) -> Result<Vec<u8>, NotMade> {
    let mut paper = Paper {
        bytes: Vec::new(),
        most: with.most,
        cancel: with.cancel,
    };
    match write(&mut paper) {
        Ok(()) => Ok(paper.bytes),
        Err(_) if with.cancel.is_cancelled() => Err(NotMade::Cancelled),
        // The size was looked at, so nothing else stops it but the end of the paper.
        Err(_) => Err(NotMade::NotSmaller),
    }
}

/// Whether `pixels` are as many as they say.
fn is_whole(pixels: &Pixels) -> bool {
    let all = u64::from(pixels.width) * u64::from(pixels.height);
    all > 0 && all.checked_mul(4) == u64::try_from(pixels.rgba.len()).ok()
}

/// The file of `pixels` in `format`, as good as one wants it who does not ask for few bytes. What shows
/// through is white in a format without that.
pub(crate) fn encoded(
    pixels: &Pixels,
    format: crate::PictureFormat,
    with: With<'_>,
) -> Result<Vec<u8>, NotMade> {
    match format {
        crate::PictureFormat::Jpeg => jpeg(pixels, JPEG, with),
        crate::PictureFormat::Png => png(pixels, with),
        // One of few colors is drawn: what is lost would show, and without loss it is short.
        crate::PictureFormat::WebP if Palette::exact(pixels).is_some() => webp_exact(pixels, with),
        crate::PictureFormat::WebP => webp(pixels, WEBP, with),
    }
}

/// Pixels as they show on white. They are looked at one by one, so that there is no second copy of a
/// large picture.
struct OnWhite<'a>(&'a Pixels);

fn on_white([red, green, blue, alpha]: [u8; 4]) -> [u8; 3] {
    if alpha == u8::MAX {
        return [red, green, blue];
    }
    let alpha = u32::from(alpha);
    [red, green, blue].map(|color| {
        let mixed = (u32::from(color) * alpha + 255 * (255 - alpha) + 127) / 255;
        u8::try_from(mixed).unwrap_or(u8::MAX)
    })
}

impl GenericImageView for OnWhite<'_> {
    type Pixel = Rgb<u8>;

    fn dimensions(&self) -> (u32, u32) {
        (self.0.width, self.0.height)
    }

    fn get_pixel(&self, x: u32, y: u32) -> Rgb<u8> {
        let at = (y as usize * self.0.width as usize + x as usize) * 4;
        let pixel = self.0.rgba[at..].first_chunk();
        Rgb(on_white(pixel.copied().unwrap_or_default()))
    }
}

/// A JPEG of `quality`, from 1 to 100.
pub(crate) fn jpeg(pixels: &Pixels, quality: u8, with: With<'_>) -> Result<Vec<u8>, NotMade> {
    if !is_whole(pixels) {
        return Err(NotMade::Broken);
    }
    if pixels.width.max(pixels.height) > LONGEST_JPEG {
        return Err(NotMade::TooLarge);
    }
    written(with, |paper| {
        let mut encoder = JpegEncoder::new_with_quality(paper, quality);
        if let Some(camera) = with.camera {
            encoder.set_exif_metadata(camera.to_vec()).ok();
        }
        encoder.encode_image(&OnWhite(pixels))
    })
}

/// A WEBP of `quality`, from 1 to 100.
pub(crate) fn webp(pixels: &Pixels, quality: u8, with: With<'_>) -> Result<Vec<u8>, NotMade> {
    if !is_whole(pixels) {
        return Err(NotMade::Broken);
    }
    if pixels.width.max(pixels.height) > LONGEST_WEBP {
        return Err(NotMade::TooLarge);
    }
    let mut config = webp_lossy::Config::new(f32::from(quality));
    // Those that take longer save little.
    config.method = 2;
    let mut encoder = webp_lossy::Encoder::new(config);
    if let Some(camera) = with.camera {
        encoder.set_exif(camera.to_vec());
    }
    let made = encoder.encode_rgba(pixels.width, pixels.height, &pixels.rgba);
    let made = made.map_err(|_| NotMade::Broken)?;
    written(with, |paper| paper.write_all(&made))
}

/// A WEBP that has the very pixels.
fn webp_exact(pixels: &Pixels, with: With<'_>) -> Result<Vec<u8>, NotMade> {
    if pixels.width.max(pixels.height) > LONGEST_WEBP {
        return Err(NotMade::TooLarge);
    }
    written(with, |paper| {
        let mut encoder = WebPEncoder::new_lossless(paper);
        if let Some(camera) = with.camera {
            encoder.set_exif_metadata(camera.to_vec()).ok();
        }
        let color = ExtendedColorType::Rgba8;
        encoder.encode(&pixels.rgba, pixels.width, pixels.height, color)
    })
}

/// Whether nothing shows through `pixels`.
pub(crate) fn is_opaque(pixels: &Pixels) -> bool {
    pixels
        .rgba
        .iter()
        .skip(3)
        .step_by(4)
        .all(|alpha| *alpha == u8::MAX)
}

fn is_gray(pixels: &Pixels) -> bool {
    let all = pixels.rgba.as_chunks::<4>().0;
    all.iter()
        .all(|[red, green, blue, _]| red == green && green == blue)
}

/// A PNG that keeps no more of each pixel than it has.
pub(crate) fn png(pixels: &Pixels, with: With<'_>) -> Result<Vec<u8>, NotMade> {
    let color = match (is_gray(pixels), is_opaque(pixels)) {
        (true, true) => ColorType::Grayscale,
        (true, false) => ColorType::GrayscaleAlpha,
        (false, true) => ColorType::Rgb,
        (false, false) => ColorType::Rgba,
    };
    png_of(
        pixels,
        color,
        with,
        |[red, green, blue, alpha], row| match color {
            ColorType::Grayscale => row.push(red),
            ColorType::GrayscaleAlpha => row.extend([red, alpha]),
            ColorType::Rgb => row.extend([red, green, blue]),
            _ => row.extend([red, green, blue, alpha]),
        },
    )
}

/// A PNG of what `pixels` show on white, and whether it is gray.
pub(crate) fn png_on_white(
    pixels: &Pixels,
    cancel: &CancelToken,
) -> Result<(Vec<u8>, bool), NotMade> {
    let with = With {
        camera: None,
        most: usize::MAX,
        cancel,
    };
    let is_gray = is_gray(pixels);
    let color = if is_gray {
        ColorType::Grayscale
    } else {
        ColorType::Rgb
    };
    let made = png_of(pixels, color, with, |pixel, row| {
        let color = on_white(pixel);
        if is_gray {
            row.push(color[0]);
        } else {
            row.extend(color);
        }
    })?;
    Ok((made, is_gray))
}

/// A PNG of `pixels`, each of which `put` writes as `color` has it.
fn png_of(
    pixels: &Pixels,
    color: ColorType,
    with: With<'_>,
    put: impl Fn([u8; 4], &mut Vec<u8>),
) -> Result<Vec<u8>, NotMade> {
    if !is_whole(pixels) {
        return Err(NotMade::Broken);
    }
    let width = pixels.width as usize;
    let mut info = Info::with_size(pixels.width, pixels.height);
    info.color_type = color;
    let rows = pixels.rgba.chunks_exact(width * 4).map(|row| {
        let mut line = Vec::with_capacity(width * 4);
        for pixel in row.as_chunks::<4>().0 {
            put(*pixel, &mut line);
        }
        line
    });
    png_rows(info, (Compression::Balanced, None), rows, with)
}

/// A PNG as `info` tells it, of `rows`.
fn png_rows<'a>(
    mut info: Info<'a>,
    (compression, filter): (Compression, Option<Filter>),
    rows: impl Iterator<Item = Vec<u8>>,
    with: With<'a>,
) -> Result<Vec<u8>, NotMade> {
    /// How much is packed before it is written.
    const PART: usize = 256 * 1024;
    info.exif_metadata = with.camera.map(Cow::Borrowed);
    written(with, |paper| {
        let mut encoder = png::Encoder::with_info(paper, info)?;
        encoder.set_compression(compression);
        if let Some(filter) = filter {
            encoder.set_filter(filter);
        }
        let mut writer = encoder.write_header()?;
        let mut stream = writer.stream_writer_with_size(PART)?;
        for row in rows {
            stream.write_all(&row)?;
        }
        stream.finish()?;
        writer.finish()
    })
}

/// A picture of few colors: which they are, and which of them each pixel has.
pub(crate) struct Palette {
    colors: Vec<[u8; 4]>,
    pixels: Vec<u8>,
    size: (u32, u32),
}

impl Palette {
    /// The colors of `pixels`, when they are few.
    pub fn exact(pixels: &Pixels) -> Option<Palette> {
        let mut known: HashMap<[u8; 4], u8> = HashMap::new();
        let mut colors = Vec::new();
        let mut places = Vec::new();
        // Most have the color of the one before them.
        let mut last = None;
        for pixel in pixels.rgba.as_chunks::<4>().0 {
            let place = if let Some((color, place)) = last
                && color == *pixel
            {
                place
            } else if let Some(place) = known.get(pixel) {
                *place
            } else {
                let place = u8::try_from(colors.len()).ok()?;
                known.insert(*pixel, place);
                colors.push(*pixel);
                place
            };
            last = Some((*pixel, place));
            places.push(place);
        }
        Some(Palette {
            colors,
            pixels: places,
            size: (pixels.width, pixels.height),
        })
    }

    /// The colors that are nearest to those of `pixels`; `None` when they are no better than `least`, from
    /// 0 to 100.
    pub fn near(pixels: &Pixels, least: u8, cancel: &CancelToken) -> Option<Palette> {
        let all: &[RGBA] = bytemuck::try_cast_slice(&pixels.rgba).ok()?;
        let (width, height) = (pixels.width as usize, pixels.height as usize);
        let mut attributes = Attributes::new();
        attributes.set_quality(least, 100).ok()?;
        let stop = cancel.clone();
        attributes.set_progress_callback(move |_| {
            if stop.is_cancelled() {
                imagequant::ControlFlow::Break
            } else {
                imagequant::ControlFlow::Continue
            }
        });
        let mut image = attributes
            .new_image_borrowed(all, width, height, 0.0)
            .ok()?;
        let mut found = attributes.quantize(&mut image).ok()?;
        found.set_dithering_level(1.0).ok()?;
        let (colors, places) = found.remapped(&mut image).ok()?;
        let color = |color: RGBA| [color.r, color.g, color.b, color.a];
        Some(Palette {
            colors: colors.into_iter().map(color).collect(),
            pixels: places,
            size: (pixels.width, pixels.height),
        })
    }

    /// The PNG of it.
    pub fn png(mut self, with: With<'_>) -> Result<Vec<u8>, NotMade> {
        self.sort();
        let depth = match self.colors.len() {
            0..=2 => BitDepth::One,
            3..=4 => BitDepth::Two,
            5..=16 => BitDepth::Four,
            _ => BitDepth::Eight,
        };
        let mut info = Info::with_size(self.size.0, self.size.1);
        info.color_type = ColorType::Indexed;
        info.bit_depth = depth;
        let colors: Vec<u8> = self
            .colors
            .iter()
            .flat_map(|color| color[..3].to_vec())
            .collect();
        info.palette = Some(colors.into());
        // Those behind the last that something shows through are left out.
        let clear = self.colors.iter().take_while(|color| color[3] < u8::MAX);
        let clear: Vec<u8> = clear.map(|color| color[3]).collect();
        if !clear.is_empty() {
            info.trns = Some(clear.into());
        }
        let bits = depth as usize;
        let rows = self
            .pixels
            .chunks_exact(self.size.0.max(1) as usize)
            .map(|row| {
                let parts = row.chunks(8 / bits);
                let packed = parts.map(|part| {
                    let places = part.iter().enumerate();
                    places.fold(0, |byte, (at, place)| byte | place << (8 - bits * (at + 1)))
                });
                packed.collect()
            });
        // The number of a color says nothing of the one beside it.
        png_rows(
            info,
            (Compression::High, Some(Filter::NoFilter)),
            rows,
            with,
        )
    }

    /// Puts the colors that something shows through first.
    fn sort(&mut self) {
        let mut order: Vec<usize> = (0..self.colors.len()).collect();
        order.sort_by_key(|at| self.colors[*at][3]);
        let mut places = [0; COLORS];
        for (to, from) in order.iter().enumerate() {
            places[*from] = u8::try_from(to).unwrap_or_default();
        }
        self.colors = order.iter().map(|at| self.colors[*at]).collect();
        for pixel in &mut self.pixels {
            *pixel = places[usize::from(*pixel)];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(cancel: &CancelToken) -> With<'_> {
        With {
            camera: None,
            most: usize::MAX,
            cancel,
        }
    }

    /// `width` pixels in each of three rows, of `colors` colors, the first of them clear.
    fn of_colors(colors: u32, width: u32) -> Pixels {
        let pixel = |at: u32| {
            let [_, _, high, low] = (at % colors).to_be_bytes();
            [
                low,
                high,
                200,
                if at.is_multiple_of(colors) { 0 } else { 255 },
            ]
        };
        Pixels {
            width,
            height: 3,
            rgba: (0..width * 3).flat_map(pixel).collect(),
        }
    }

    fn shown(bytes: &[u8]) -> Vec<u8> {
        let image = image::load_from_memory(bytes).expect("a picture");
        image.into_rgba8().into_raw()
    }

    #[test]
    fn a_palette_keeps_every_pixel() {
        let cancel = CancelToken::new();
        for colors in [1, 2, 3, 4, 5, 16, 17, 256] {
            for width in [1, 7, 100] {
                let pixels = of_colors(colors, width);
                let palette = Palette::exact(&pixels).expect("few colors");
                let made = palette.png(with(&cancel)).expect("written");
                assert_eq!(shown(&made), pixels.rgba, "{colors} {width}");
            }
        }
        assert!(Palette::exact(&of_colors(257, 100)).is_none());
    }

    #[test]
    fn a_format_keeps_what_it_can() {
        let cancel = CancelToken::new();
        let pixels = of_colors(300, 100);
        let made = png(&pixels, with(&cancel)).expect("written");
        assert_eq!(shown(&made), pixels.rgba);
        let made = webp_exact(&pixels, with(&cancel)).expect("written");
        assert_eq!(shown(&made), pixels.rgba);
        let (made, is_gray) = png_on_white(&pixels, &cancel).expect("written");
        assert!(!is_gray);
        assert_eq!(shown(&made)[..4], [255; 4]);
        assert_eq!(shown(&made)[4..], pixels.rgba[4..]);
    }

    #[test]
    fn it_stops_where_it_is_told_to() {
        let cancel = CancelToken::new();
        let pixels = of_colors(1000, 1000);
        let whole = jpeg(&pixels, 90, with(&cancel)).expect("written").len();
        let most = |most| With {
            most,
            ..with(&cancel)
        };
        assert!(jpeg(&pixels, 90, most(whole)).is_ok());
        let less = most(whole - 1);
        assert_eq!(jpeg(&pixels, 90, less), Err(NotMade::NotSmaller));
        assert_eq!(webp(&pixels, 90, most(100)), Err(NotMade::NotSmaller));
        assert_eq!(png(&pixels, most(100)), Err(NotMade::NotSmaller));
        cancel.cancel();
        assert_eq!(png(&pixels, with(&cancel)), Err(NotMade::Cancelled));
    }

    #[test]
    fn what_no_format_holds_is_refused() {
        let cancel = CancelToken::new();
        let long = Pixels {
            width: 70_000,
            height: 1,
            rgba: vec![255; 280_000],
        };
        assert_eq!(jpeg(&long, 90, with(&cancel)), Err(NotMade::TooLarge));
        assert_eq!(webp(&long, 90, with(&cancel)), Err(NotMade::TooLarge));
        assert_eq!(webp_exact(&long, with(&cancel)), Err(NotMade::TooLarge));
        assert!(png(&long, with(&cancel)).is_ok());
        let short = Pixels {
            rgba: vec![0; 7],
            ..long
        };
        assert_eq!(jpeg(&short, 90, with(&cancel)), Err(NotMade::Broken));
        assert_eq!(png(&short, with(&cancel)), Err(NotMade::Broken));
    }
}
