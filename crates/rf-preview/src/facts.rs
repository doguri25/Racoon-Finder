//! What a camera wrote into a photo (EXIF).
//!
//! What is written may be damaged or made up, so each fact is looked at on its own: one that makes
//! no sense is left out and the others stay.

use std::borrow::Cow;
use std::io::{BufRead, Cursor, Seek};

use exif::{DateTime, Reader};
use rf_core::Moment;

use crate::tags::{Tags, Value};
use crate::{PictureKind, guarded};

/// What a camera wrote about a photo. A fact the file does not hold, or that makes no sense, is
/// `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// When it was taken, by the camera's clock.
    pub taken: Option<Moment>,
    /// The camera: its maker and model.
    pub camera: Option<String>,
    pub lens: Option<String>,
    /// How long it was exposed, in seconds, as a fraction: `(1, 250)`.
    pub exposure: Option<(u32, u32)>,
    /// The aperture as an f-number.
    pub aperture: Option<f64>,
    /// The focal length in millimetres.
    pub focal: Option<f64>,
    pub iso: Option<u32>,
    /// Where it was taken: degrees north and east, with south and west below zero.
    pub place: Option<(f64, f64)>,
}

/// How a raw file of Fujifilm begins, and where it tells the places of its parts.
pub(crate) const FUJIFILM: &[u8] = b"FUJIFILMCCD-RAW ";
pub(crate) const FUJIFILM_PLACES: usize = 84;

/// The longest name of a camera or lens that is kept.
const LONGEST_NAME: usize = 100;

/// What the camera wrote into the picture `bytes` hold, called one of `kind`.
pub fn facts(bytes: &[u8], kind: PictureKind) -> Facts {
    let told = || of(Tags::of(&camera_block(bytes, kind)?)?);
    guarded(told).flatten().unwrap_or_default()
}

/// The block that the camera wrote into the picture `bytes` hold, called one of `kind`: a TIFF of its own,
/// with nothing but what it tells. Of a TIFF and most raw files it is the file itself.
pub fn camera_block(bytes: &[u8], kind: PictureKind) -> Option<Cow<'_, [u8]>> {
    if matches!(kind.inside(bytes), PictureKind::Svg | PictureKind::Psd) {
        return None;
    }
    let block = || match carried_plainly(bytes) {
        Some(block) => Some(Cow::Borrowed(block)),
        None => carried_deeply(bytes).map(Cow::Owned),
    };
    guarded(block).flatten()
}

/// The block of a file whose parts say their lengths, or that is such a block itself.
fn carried_plainly(bytes: &[u8]) -> Option<&[u8]> {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
    if Tags::of(bytes).is_some() {
        return Some(bytes);
    }
    let part = |at: usize, count: usize| bytes.get(at..)?.get(..count);
    let four = |at: usize| bytes.get(at..)?.first_chunk::<4>().copied();
    if bytes.starts_with(PNG) {
        let mut at = PNG.len();
        loop {
            let length = usize::try_from(u32::from_be_bytes(four(at)?)).ok()?;
            if four(at + 4)? == *b"eXIf" {
                return part(at + 8, length);
            }
            // Its length, its name and its checksum besides.
            at = at.checked_add(length)?.checked_add(12)?;
        }
    }
    if bytes.starts_with(b"RIFF") && part(8, 4)? == b"WEBP" {
        let mut at = 12;
        loop {
            let length = usize::try_from(u32::from_le_bytes(four(at + 4)?)).ok()?;
            if four(at)? == *b"EXIF" {
                let block = part(at + 8, length)?;
                // As a JPEG carries it, which some programs do here too.
                return Some(block.strip_prefix(b"Exif\0\0").unwrap_or(block));
            }
            at = at.checked_add(length.next_multiple_of(2))?.checked_add(8)?;
        }
    }
    None
}

/// The block of a JPEG or a HEIF: the library takes no more than 128 KB for it. A raw file of
/// Fujifilm carries a small JPEG that has it.
fn carried_deeply(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = bytes;
    if bytes.starts_with(FUJIFILM) {
        let place = bytes.get(FUJIFILM_PLACES..)?.first_chunk()?;
        bytes = bytes.get(usize::try_from(u32::from_be_bytes(*place)).ok()?..)?;
    }
    if bytes.starts_with(b"\xff\xd8") {
        return exif::get_exif_attr_from_jpeg(&mut Cursor::new(bytes)).ok();
    }
    of_heif(&mut Cursor::new(bytes))
}

/// The block of a HEIF.
pub(crate) fn of_heif(from: &mut (impl BufRead + Seek)) -> Option<Vec<u8>> {
    let mut reader = Reader::new();
    reader.continue_on_error(true);
    let exif = reader
        .read_from_container(from)
        .or_else(|error| error.distill_partial_result(|_| {}))
        .ok()?;
    Some(exif.buf().to_vec())
}

/// The numbers of what is looked for: in the first directory, in the one of how a photo was taken,
/// and in the one of where.
pub(crate) mod tag {
    pub const TURN: u16 = 0x0112;
    pub const MAKER: u16 = 0x010f;
    pub const MODEL: u16 = 0x0110;
    pub const HOW: u16 = 0x8769;
    pub const WHERE: u16 = 0x8825;

    pub const EXPOSURE: u16 = 0x829a;
    pub const APERTURE: u16 = 0x829d;
    pub const ISO: u16 = 0x8827;
    pub const TAKEN: u16 = 0x9003;
    pub const DIGITIZED: u16 = 0x9004;
    pub const FOCAL: u16 = 0x920a;
    pub const LENS: u16 = 0xa434;

    pub const NORTH_OR_SOUTH: u16 = 1;
    pub const NORTH: u16 = 2;
    pub const EAST_OR_WEST: u16 = 3;
    pub const EAST: u16 = 4;
}

/// When the photo that `tags` are of was taken.
pub(crate) fn when(tags: Tags<'_>) -> Option<Moment> {
    taken(tags, tags.value(tags.first()?, tag::HOW)?.number()?)
}

/// The same, as the directory at `how` says, which is the one of how the photo was taken.
pub(crate) fn taken(tags: Tags<'_>, how: u32) -> Option<Moment> {
    let told = |tag| moment(tags.value(how, tag)?.text()?);
    told(tag::TAKEN).or_else(|| told(tag::DIGITIZED))
}

/// Whether a picture whose turn is this number shows turned by a quarter.
pub(crate) fn is_quarter(turn: u32) -> bool {
    (5..=8).contains(&turn)
}

/// The camera's name, as the directory at `first` says, which is the one of the picture.
pub(crate) fn camera_of(tags: Tags<'_>, first: u32) -> Option<String> {
    let told = |tag| tags.value(first, tag)?.text();
    camera(told(tag::MAKER), told(tag::MODEL))
}

fn of(tags: Tags<'_>) -> Option<Facts> {
    let first = tags.first()?;
    let told = |tag| tags.value(first, tag);
    let how = told(tag::HOW).and_then(Value::number);
    let how = |tag| tags.value(how?, tag);
    let place = told(tag::WHERE).and_then(Value::number);
    let place = |tag| tags.value(place?, tag);
    Some(Facts {
        taken: when(tags),
        camera: camera_of(tags, first),
        lens: text(how(tag::LENS)),
        exposure: fraction(how(tag::EXPOSURE)),
        aperture: number(how(tag::APERTURE)),
        focal: number(how(tag::FOCAL)),
        iso: how(tag::ISO).and_then(Value::number).filter(|iso| *iso > 0),
        place: placed(
            degrees(place(tag::NORTH), place(tag::NORTH_OR_SOUTH), b"S", 90.0),
            degrees(place(tag::EAST), place(tag::EAST_OR_WEST), b"W", 180.0),
        ),
    })
}

/// A name: without the spaces some cameras fill it up with, and without what would break a line.
fn text(value: Option<Value<'_>>) -> Option<String> {
    name(value?.text()?)
}

/// [`text`] of these bytes.
fn name(text: &[u8]) -> Option<String> {
    // A letter takes four bytes at most.
    let text = String::from_utf8_lossy(&text[..text.len().min(4 * LONGEST_NAME)]);
    let shown: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(LONGEST_NAME)
        .collect();
    let shown = shown.trim();
    (!shown.is_empty()).then(|| shown.to_owned())
}

/// The camera's name: the model alone when it says its maker already (`Canon EOS R5`).
pub(crate) fn camera(maker: Option<&[u8]>, model: Option<&[u8]>) -> Option<String> {
    let (maker, model) = match (maker.and_then(name), model.and_then(name)) {
        (Some(maker), Some(model)) => (maker, model),
        (maker, model) => return model.or(maker),
    };
    let first = |name: &str| name.split_whitespace().next().unwrap_or("").to_lowercase();
    if first(&maker) == first(&model) {
        Some(model)
    } else {
        Some(format!("{maker} {model}"))
    }
}

/// The date and time that a camera writes as `text`, when there can be such.
pub(crate) fn moment(text: &[u8]) -> Option<Moment> {
    let date = DateTime::from_ascii(text).ok()?;
    let sound = date.year >= 1800
        && (1..=12).contains(&date.month)
        && (1..=31).contains(&date.day)
        && date.hour < 24
        && date.minute < 60
        && date.second <= 60;
    sound.then_some(Moment {
        year: date.year,
        month: date.month,
        day: date.day,
        hour: date.hour,
        minute: date.minute,
        second: date.second,
    })
}

fn fraction(value: Option<Value<'_>>) -> Option<(u32, u32)> {
    value?
        .fraction(0)
        .filter(|(above, below)| *above > 0 && *below > 0)
}

fn number(value: Option<Value<'_>>) -> Option<f64> {
    fraction(value).map(|(above, below)| f64::from(above) / f64::from(below))
}

fn placed(north: Option<f64>, east: Option<f64>) -> Option<(f64, f64)> {
    let (north, east) = (north?, east?);
    // Where a camera without a fix says it is.
    (north != 0.0 || east != 0.0).then_some((north, east))
}

/// Degrees, minutes and seconds as degrees, below zero when `side` says `below`.
fn degrees(
    value: Option<Value<'_>>,
    side: Option<Value<'_>>,
    below: &[u8],
    most: f64,
) -> Option<f64> {
    let value = value?;
    value.fraction(0)?;
    let mut degrees = 0.0;
    for (index, size) in [1.0, 60.0, 3600.0].into_iter().enumerate() {
        // One without minutes or seconds is whole.
        let (above, under) = value.fraction(index).unwrap_or((0, 1));
        if under == 0 {
            return None;
        }
        degrees += f64::from(above) / f64::from(under) / size;
    }
    if !(0.0..=most).contains(&degrees) {
        return None;
    }
    Some(if side.and_then(Value::text) == Some(below) {
        -degrees
    } else {
        degrees
    })
}
