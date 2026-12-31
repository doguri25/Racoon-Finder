//! The parts of a JPEG that its picture is made of.

/// A JPEG without what is no part of its picture.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Jpeg<'a> {
    /// The file, one part after the other.
    pub parts: Vec<&'a [u8]>,
    /// As it is stored: how it is turned to show is said elsewhere.
    pub size: (u32, u32),
    pub is_gray: bool,
}

const BEGIN: u8 = 0xd8;
const END: u8 = 0xd9;
/// What its pixels follow.
const SCAN: u8 = 0xda;
/// The one that says how the colors are kept, and the others of programs, which do not matter here.
const COLORS: u8 = 0xee;
const OF_PROGRAMS: std::ops::RangeInclusive<u8> = 0xe0..=0xef;
const WORDS: u8 = 0xfe;

/// The parts of the JPEG in `bytes`: `None` for one that not every program reads (of four colors, packed in
/// a rare way), and for one that is damaged or cut off.
pub(crate) fn parts(bytes: &[u8]) -> Option<Jpeg<'_>> {
    let begin = bytes.get(..2).filter(|begin| *begin == [0xff, BEGIN])?;
    let mut parts = vec![begin];
    let mut frame = None;
    let mut says_colors = false;
    let mut at = 2;
    let scan = loop {
        let (marker, part) = part_at(bytes, &mut at)?;
        match marker {
            SCAN => break at - part.len(),
            // The usual ways: whole, in steps, and with more tables.
            0xc0..=0xc2 if frame.is_none() => frame = Some(part),
            // The tables of the usual ways.
            0xc4 | 0xdb | 0xdd => {}
            COLORS => says_colors = true,
            WORDS => continue,
            marker if OF_PROGRAMS.contains(&marker) => continue,
            _ => return None,
        }
        parts.push(part);
    };
    parts.push(&bytes[scan..end_of(bytes, scan)?]);

    // Its length, the bits of a color, the height and the width, and how many colors there are.
    let &[
        _,
        _,
        _,
        _,
        8,
        high,
        low,
        wide,
        narrow,
        colors,
        ref kinds @ ..,
    ] = frame?
    else {
        return None;
    };
    let is_gray = match colors {
        1 => true,
        // Kept as red, green and blue themselves, which only their names say here.
        3 if !says_colors && kinds.iter().step_by(3).eq(b"RGB") => return None,
        3 => false,
        _ => return None,
    };
    let side = |high, low| u32::from(u16::from_be_bytes([high, low]));
    Some(Jpeg {
        parts,
        size: (side(wide, narrow), side(high, low)),
        is_gray,
    })
}

/// Whether the JPEG in `bytes` ends before its picture does. Who reads such a one makes the rest of it
/// gray, and says nothing. What cannot be followed as far as its pixels is left to who reads it.
pub(crate) fn is_cut_off(bytes: &[u8]) -> bool {
    let mut at = 2;
    if !bytes.starts_with(&[0xff, BEGIN]) {
        return false;
    }
    loop {
        match part_at(bytes, &mut at) {
            Some((SCAN, part)) => return end_of(bytes, at - part.len()).is_none(),
            Some(_) => {}
            None => return false,
        }
    }
}

/// The part that begins at `at`, with its marker; `at` is behind it then.
fn part_at<'a>(bytes: &'a [u8], at: &mut usize) -> Option<(u8, &'a [u8])> {
    // There may be more of the first byte than one.
    while *bytes.get(*at)? == 0xff && *bytes.get(*at + 1)? == 0xff {
        *at += 1;
    }
    let &[0xff, marker, high, low] = bytes.get(*at..)?.first_chunk()? else {
        return None;
    };
    // Those without a length stand only among the pixels.
    if matches!(marker, 0 | 1 | 0xd0..=END) {
        return None;
    }
    let length = usize::from(u16::from_be_bytes([high, low]));
    let part = bytes.get(*at..)?.get(..length + 2)?;
    *at += part.len();
    (length >= 2).then_some((marker, part))
}

/// Where the picture ends whose first pixels are told of at `scan`: behind its last marker. `None` when it
/// is cut off.
fn end_of(bytes: &[u8], scan: usize) -> Option<usize> {
    let mut at = scan;
    loop {
        // Among them every such byte of a color is followed by a 0.
        at += bytes.get(at..)?.iter().position(|byte| *byte == 0xff)?;
        match *bytes.get(at + 1)? {
            END => return Some(at + 2),
            0 | 0xd0..=0xd7 => at += 2,
            0xff => at += 1,
            // More pixels, or tables for them.
            _ => {
                part_at(bytes, &mut at)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use image::codecs::jpeg::JpegEncoder;
    use image::{GrayImage, ImageEncoder as _, RgbImage};

    use super::*;

    fn written(gray: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 80);
        encoder
            .set_exif_metadata(b"II*\0 where it was".to_vec())
            .expect("set");
        encoder.set_icc_profile(vec![7; 100]).expect("set");
        let byte = |value: u32| u8::try_from(value).expect("a byte");
        let made = if gray {
            encoder.encode_image(&GrayImage::from_fn(30, 20, |x, _| [byte(x * 8)].into()))
        } else {
            let color = |x, y| [byte(x * 8), byte(y), 0].into();
            encoder.encode_image(&RgbImage::from_fn(30, 20, color))
        };
        made.expect("a photo");
        bytes
    }

    #[test]
    fn only_its_picture_is_left() {
        for gray in [true, false] {
            let mut bytes = written(gray);
            let own = image::load_from_memory(&bytes).expect("a photo");
            bytes.extend(b"\xff\xd8 and a video");
            let found = parts(&bytes).expect("a photo");
            assert_eq!((found.size, found.is_gray), ((30, 20), gray));
            let made = found.parts.concat();
            assert!(made.ends_with(&[0xff, END]));
            assert!(
                !made
                    .windows(5)
                    .any(|part| part == b"where" || part == [7; 5])
            );
            assert_eq!(image::load_from_memory(&made).expect("a photo"), own);
        }
    }

    #[test]
    fn a_damaged_one_is_none() {
        let whole = written(false);
        for length in 0..whole.len() {
            assert_eq!(parts(&whole[..length]), None, "{length}");
        }
        for at in 0..whole.len() {
            let mut bytes = whole.clone();
            bytes[at] = 0xff;
            let _ = parts(&bytes);
            bytes[at] = 0;
            let _ = parts(&bytes);
        }
        // Four colors, and more bits for each.
        let frame = whole
            .windows(2)
            .position(|two| two == [0xff, 0xc0])
            .expect("a frame");
        for (at, value) in [(9, 4), (4, 12)] {
            let mut bytes = whole.clone();
            bytes[frame + at] = value;
            assert_eq!(parts(&bytes), None);
        }
    }
}
