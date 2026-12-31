//! What the colors of a picture's pixels are measured by, when that is not what a screen takes for
//! granted.
//!
//! [`read`](crate::read) gives the numbers as the file has them. A phone writes a photo in a space that
//! is wider than sRGB, and says so in the file: taken for sRGB its numbers look dull.

use std::io::Cursor;
use std::time::Duration;

use image::{ImageDecoder as _, ImageReader};
use rf_vfs::CancelToken;

use crate::bounded::{Bounded, Limit, big};
use crate::boxes::Boxes;
use crate::picture::decoder_limits;
use crate::{Limits, PictureKind, guarded};

/// What the colors of a picture are measured by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Profile {
    /// As this ICC profile says, which nobody has looked at yet.
    Icc(Vec<u8>),
    /// The wide space of phones: the primaries of P3 with the curve of sRGB.
    DisplayP3,
}

/// The largest profile that is taken out of a HEIF: those of phones have some hundred bytes, and those
/// of printers a few million.
const LARGEST: u64 = 4 * 1024 * 1024;

/// What the colors that [`read`](crate::read) gives of the picture in `bytes`, called one of `kind`, are
/// measured by; `None` for sRGB, or when the file does not say.
pub fn profile(bytes: &[u8], kind: PictureKind, limits: Limits) -> Option<Profile> {
    guarded(|| match kind.inside(bytes) {
        // Drawn into sRGB there.
        PictureKind::System if cfg!(target_os = "macos") => None,
        PictureKind::System => of_heif(bytes),
        kind => {
            let mut reader = ImageReader::with_format(Cursor::new(bytes), kind.format()?);
            reader.limits(decoder_limits(limits));
            let profile = reader.into_decoder().ok()?.icc_profile().ok()??;
            Some(Profile::Icc(profile))
        }
    })?
}

/// The one of the picture that a HEIF or an AVIF shows: others in it, as the one that says how bright its
/// parts are, have their own.
fn of_heif(bytes: &[u8]) -> Option<Profile> {
    const LIMIT: Limit = Limit {
        most: 4 * LARGEST,
        latest: Duration::from_secs(10),
        reach: u64::MAX,
    };
    let cancel = CancelToken::new();
    let length = u64::try_from(bytes.len()).ok()?;
    let mut file = Cursor::new(bytes);
    let mut from = Bounded::new(&mut file, length, LIMIT, &cancel);
    let mut boxes = Boxes::new(&mut from);
    // Its version comes first.
    let meta = boxes.outermost(*b"meta")?.after(4)?;
    let shown = boxes.find(meta, *b"pitm")?;
    let shown = boxes.bytes(shown)?;
    let shown = match shown.first()? {
        0 => short(&shown, 4)?,
        _ => big(&shown, 4)?,
    };
    let kinds = boxes.find(meta, *b"iprp")?;
    let places = boxes.find(kinds, *b"ipma")?;
    let own = said_of(shown, &boxes.first_of(places, LARGEST)?)?;
    let kinds = boxes.find(kinds, *b"ipco")?;
    let mut at = 0;
    let mut found = None;
    boxes.each(kinds, |boxes, part| {
        at += 1;
        if part.kind == *b"colr" && own.contains(&at) {
            found = boxes
                .first_of(part, LARGEST)
                .and_then(|said| of_colr(&said));
        }
        found.is_some()
    });
    found
}

/// The number in the two bytes of `from` that begin at `at`, the largest first.
fn short(from: &[u8], at: usize) -> Option<u32> {
    let bytes = from.get(at..)?.first_chunk()?;
    Some(u16::from_be_bytes(*bytes).into())
}

/// The places, from 1, of what is said of the picture `item`, as the box in `bytes` has them.
fn said_of(item: u32, bytes: &[u8]) -> Option<Vec<usize>> {
    let (version, wide) = (*bytes.first()?, bytes.get(3)? & 1 == 1);
    let mut at = 8;
    for _ in 0..big(bytes, 4)? {
        let found = if version == 0 {
            at += 2;
            short(bytes, at - 2)?
        } else {
            at += 4;
            big(bytes, at - 4)?
        };
        let count = usize::from(*bytes.get(at)?);
        at += 1;
        let size = if wide { 2 } else { 1 };
        let places = bytes.get(at..)?.get(..count * size)?;
        at += places.len();
        if found == item {
            // The highest bit says whether it can be left out.
            let place = |place: &[u8]| match *place {
                [place] => usize::from(place & 0x7f),
                [high, low] => usize::from(u16::from_be_bytes([high & 0x7f, low])),
                _ => 0,
            };
            return Some(places.chunks(size).map(place).collect());
        }
    }
    None
}

/// What the box of a color says in `bytes`.
fn of_colr(bytes: &[u8]) -> Option<Profile> {
    const P3: u32 = 12;
    let (kind, said) = bytes.split_first_chunk::<4>()?;
    match kind {
        b"prof" | b"rICC" => Some(Profile::Icc(said.to_vec())),
        b"nclx" if short(said, 0)? == P3 => Some(Profile::DisplayP3),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(kind: [u8; 4], holds: &[&[u8]]) -> Vec<u8> {
        let holds = holds.concat();
        let length = u32::try_from(holds.len() + 8).expect("small");
        [&length.to_be_bytes()[..], &kind, &holds].concat()
    }

    /// A HEIF of two pictures, of which it shows the second: that is said to have what is at `places`.
    fn heif(wide: bool, places: &[u8]) -> Vec<u8> {
        let small = part(*b"colr", &[b"prof", b"the small one"]);
        let size = part(*b"ispe", &[&[0; 12]]);
        let icc = part(*b"colr", &[b"prof", b"the large one"]);
        let p3 = part(*b"colr", &[b"nclx", &[0, 12, 0, 13, 0, 1, 0x80]]);
        let plain = part(*b"colr", &[b"nclx", &[0, 1, 0, 13, 0, 1, 0x80]]);
        let kinds = part(*b"ipco", &[&small, &size, &icc, &p3, &plain]);
        let mut said = vec![0, 0, 0, u8::from(wide), 0, 0, 0, 2];
        for (item, places) in [(1, &[1, 2][..]), (2, places)] {
            said.extend([0, item, u8::try_from(places.len()).expect("few")]);
            for place in places {
                if wide {
                    said.push(0x80);
                    said.push(*place);
                } else {
                    said.push(0x80 | place);
                }
            }
        }
        let kinds = part(*b"iprp", &[&kinds, &part(*b"ipma", &[&said])]);
        let shown = part(*b"pitm", &[&[0, 0, 0, 0, 0, 2]]);
        let meta = part(*b"meta", &[&[0; 4], &shown, &kinds]);
        [part(*b"ftyp", &[b"heic", &[0; 4]]), meta].concat()
    }

    #[test]
    fn a_heif_tells_the_one_of_the_picture_it_shows() {
        let icc = |text: &str| Some(Profile::Icc(text.as_bytes().to_vec()));
        for (wide, places, found) in [
            (false, &[2, 3][..], icc("the large one")),
            (true, &[2, 3], icc("the large one")),
            (false, &[4], Some(Profile::DisplayP3)),
            (false, &[2, 5], None),
            (false, &[2], None),
            (false, &[], None),
        ] {
            assert_eq!(of_heif(&heif(wide, places)), found, "{places:?}");
        }
    }

    #[test]
    fn a_damaged_heif_tells_nothing() {
        let whole = heif(false, &[3]);
        assert!(of_heif(&whole).is_some());
        for length in 0..whole.len() {
            // Whatever it says, it comes back.
            let _ = of_heif(&whole[..length]);
        }
        for at in 0..whole.len() {
            let mut bytes = whole.clone();
            bytes[at] = 0xff;
            let _ = of_heif(&bytes);
        }
        assert_eq!(profile(b"", PictureKind::System, Limits::VIEWER), None);
        assert_eq!(profile(b"no", PictureKind::Svg, Limits::VIEWER), None);
    }
}
