//! The pictures of a file, as far as they can be drawn smaller and look the same.

use std::collections::HashSet;
use std::io::Cursor;

use image::codecs::jpeg::{JpegDecoder, JpegEncoder};
use image::imageops::FilterType;
use image::{ColorType, DynamicImage, GrayImage, ImageDecoder as _, RgbImage};
use lopdf::{Dictionary, Document, Object, Stream};

use super::open::{entry, list, part};

/// The most pixels of one, and the fewest that are worth it.
const MOST: u64 = 100_000_000;
const FEWEST: u64 = 64 * 64;
/// The longest side a JPEG can have.
const SIDE: u32 = 65_500;

/// A picture in a file: its pixels as they are, or a JPEG of them, grey or of three colours.
pub(super) struct Scan<'a> {
    stream: &'a Stream,
    width: u32,
    height: u32,
    parts: u8,
    is_jpeg: bool,
}

/// A picture as a JPEG file.
pub(super) struct Drawn {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// How many pictures are in `document`, those that are only the shape of another one aside.
pub(super) fn count(document: &Document) -> usize {
    let streams = document.objects.values();
    let streams = streams.filter_map(|object| object.as_stream().ok());
    let pictures = streams.filter(|stream| {
        let says = |key: &[u8]| entry(document, &stream.dict, key);
        says(b"Subtype") == &"Image".into() && says(b"ImageMask") != &Object::Boolean(true)
    });
    let (mut count, mut masks) = (0, HashSet::new());
    for picture in pictures {
        count += 1;
        for mask in [b"SMask".as_slice(), b"Mask"] {
            let mask = picture.dict.get(mask).and_then(Object::as_reference);
            masks.extend(mask.ok());
        }
    }
    let masks = masks.into_iter().filter(|mask| {
        let mask = document
            .objects
            .get(mask)
            .and_then(|it| it.as_stream().ok());
        mask.is_some_and(|mask| entry(document, &mask.dict, b"ImageMask") != &Object::Boolean(true))
    });
    count - masks.count().min(count)
}

impl Scan<'_> {
    /// The picture `stream`; `None` when it is none, or of a kind that would not look the same: one
    /// for print, one of a few colours or of single bits, or one whose colours stand for something
    /// else than usual.
    pub fn of<'a>(document: &Document, stream: &'a Stream) -> Option<Scan<'a>> {
        let dict = &stream.dict;
        let says = |key: &str| entry(document, dict, key.as_bytes());
        if says("Subtype") != &"Image".into() || says("ImageMask") == &Object::Boolean(true) {
            return None;
        }
        // What shows through may be told by a colour, which would not be the same any more, or by a
        // picture whose colours were mixed with this one's.
        let by_colour = !matches!(says("Mask"), Object::Null | Object::Stream(_));
        let mask = says("SMask").as_stream().ok();
        let is_mixed = mask.is_some_and(|mask| mask.dict.has(b"Matte"));
        if by_colour || is_mixed || dict.has(b"SMaskInData") || dict.has(b"F") {
            return None;
        }
        let side = |key: &str| {
            let side = u32::try_from(says(key).as_i64().ok()?).ok()?;
            (1..=SIDE).contains(&side).then_some(side)
        };
        let (width, height) = (side("Width")?, side("Height")?);
        let pixels = u64::from(width) * u64::from(height);
        let parts = parts_of(document, says("ColorSpace"))?;
        let filters = stream.filters().unwrap_or_default();
        let is_jpeg = filters == [b"DCTDecode"];
        let how = part(document, dict, b"DecodeParms");
        let is_known = if is_jpeg {
            !how.is_some_and(|how| how.has(b"ColorTransform"))
        } else {
            says("BitsPerComponent") == &8.into() && matches!(filters[..], [] | [b"FlateDecode"])
        };
        let is_plain = is_plain(document, dict, parts);
        let fits = (FEWEST..=MOST).contains(&pixels);
        (is_known && is_plain && fits).then_some(Scan {
            stream,
            width,
            height,
            parts,
            is_jpeg,
        })
    }

    /// The picture at each of `steps`, which say how many pixels there are at most to an inch of a
    /// page that is `side` inches long, and how well they are kept. `None` for a step at which it
    /// would not be much shorter than at the one before.
    pub fn drawn(&self, steps: &[(f64, u8)], side: f64) -> Option<Vec<Option<Drawn>>> {
        let mut picture = self.pixels()?;
        let mut length = self.stream.content.len();
        let mut all = Vec::with_capacity(steps.len());
        for (sharp, quality) in steps {
            let long = f64::from(picture.width().max(picture.height()));
            let share = sharp * side / long;
            if share < 1.0 {
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "it is shorter than before"
                )]
                let shorter = |side: u32| (f64::from(side) * share).round().max(1.0) as u32;
                let (width, height) = (shorter(picture.width()), shorter(picture.height()));
                picture = picture.resize_exact(width, height, FilterType::Triangle);
            }
            let mut jpeg = Vec::new();
            let encoder = JpegEncoder::new_with_quality(&mut jpeg, *quality);
            picture.write_with_encoder(encoder).ok()?;
            // Each time it loses a little, which has to be worth it.
            let is_worth = jpeg.len() < length / 4 * 3;
            if is_worth {
                length = jpeg.len();
            }
            all.push(is_worth.then(|| Drawn {
                jpeg,
                width: picture.width(),
                height: picture.height(),
            }));
        }
        Some(all)
    }

    fn pixels(&self) -> Option<DynamicImage> {
        if self.is_jpeg {
            return self.unpacked();
        }
        let length = u64::from(self.width) * u64::from(self.height) * u64::from(self.parts);
        let length = usize::try_from(length).ok()?;
        // A few bytes more are the end of a line.
        let most = length + 1024;
        let mut pixels = self.stream.decompressed_content_with_limit(most).ok()?;
        if pixels.len() < length {
            return None;
        }
        pixels.truncate(length);
        if self.parts == 1 {
            GrayImage::from_raw(self.width, self.height, pixels).map(DynamicImage::from)
        } else {
            RgbImage::from_raw(self.width, self.height, pixels).map(DynamicImage::from)
        }
    }

    fn unpacked(&self) -> Option<DynamicImage> {
        // The decoder makes three colours of the four of one for print, which is not what is asked.
        if parts_of_jpeg(&self.stream.content)? != self.parts {
            return None;
        }
        let decoder = JpegDecoder::new(Cursor::new(&self.stream.content)).ok()?;
        let (width, height) = decoder.dimensions();
        let expected = if self.parts == 1 {
            ColorType::L8
        } else {
            ColorType::Rgb8
        };
        let fits = u64::from(width) * u64::from(height) <= MOST;
        if !fits || decoder.color_type() != expected {
            return None;
        }
        DynamicImage::from_decoder(decoder).ok()
    }
}

/// How many parts a colour of `space` has, when they are grey, or red, green and blue.
fn parts_of(document: &Document, space: &Object) -> Option<u8> {
    let name = match space {
        Object::Array(space) => super::open::found(document, space.first()?),
        space => space,
    };
    match name.as_name().ok()? {
        b"DeviceGray" | b"CalGray" => Some(1),
        b"DeviceRGB" | b"CalRGB" => Some(3),
        b"ICCBased" => {
            let profile = super::open::found(document, space.as_array().ok()?.get(1)?);
            let parts = entry(document, &profile.as_stream().ok()?.dict, b"N").as_i64();
            let parts = u8::try_from(parts.ok()?).ok()?;
            matches!(parts, 1 | 3).then_some(parts)
        }
        _ => None,
    }
}

/// Whether the parts of the colours mean what they say: none is all dark, and the most all light.
fn is_plain(document: &Document, dict: &Dictionary, parts: u8) -> bool {
    let ends = list(document, dict, b"Decode");
    let plain = ends.chunks(2).all(|ends| {
        let ends: Vec<f32> = ends.iter().filter_map(|end| end.as_float().ok()).collect();
        ends == [0.0, 1.0]
    });
    ends.is_empty() || (plain && ends.len() == usize::from(parts) * 2)
}

/// How many parts each colour of the JPEG file `bytes` has, by its header.
fn parts_of_jpeg(bytes: &[u8]) -> Option<u8> {
    let mut at = 2;
    loop {
        let [mark, kind, high, low] = *bytes.get(at..at + 4)? else {
            return None;
        };
        if mark != 0xff {
            return None;
        }
        // Filling before a mark.
        if kind == 0xff {
            at += 1;
            continue;
        }
        let is_frame = matches!(kind, 0xc0..=0xcf) && !matches!(kind, 0xc4 | 0xc8 | 0xcc);
        if is_frame {
            // Its length, how many bits a part has, the height and the width come before.
            return bytes.get(at + 9).copied();
        }
        at += 2 + usize::from(u16::from_be_bytes([high, low]));
    }
}
