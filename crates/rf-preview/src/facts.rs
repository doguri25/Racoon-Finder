//! What a camera wrote into a photo (EXIF).
//!
//! What is written may be damaged or made up, so each fact is looked at on its own: one that makes
//! no sense is left out and the others stay.

use std::io::Cursor;

use exif::{DateTime, Exif, In, Reader, Tag, Value};

use crate::{PictureKind, guarded};

/// What a camera wrote about a photo. A fact the file does not hold, or that makes no sense, is
/// `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// When it was taken, by the camera's clock.
    pub taken: Option<Taken>,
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

/// A date and a time of a camera's clock, which knows no time zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Taken {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// The longest name of a camera or lens that is kept.
const LONGEST_NAME: usize = 100;

/// What the camera wrote into the picture `bytes` hold, called one of `kind`.
pub fn facts(bytes: &[u8], kind: PictureKind) -> Facts {
    if matches!(kind.inside(bytes), PictureKind::Svg | PictureKind::Psd) {
        return Facts::default();
    }
    guarded(|| {
        let mut reader = Reader::new();
        reader.continue_on_error(true);
        let exif = reader
            .read_from_container(&mut Cursor::new(bytes))
            .or_else(|error| error.distill_partial_result(|_| {}))
            .ok()?;
        Some(of(&exif))
    })
    .flatten()
    .unwrap_or_default()
}

fn of(exif: &Exif) -> Facts {
    Facts {
        taken: taken(exif, Tag::DateTimeOriginal).or_else(|| taken(exif, Tag::DateTimeDigitized)),
        camera: camera(text(exif, Tag::Make), text(exif, Tag::Model)),
        lens: text(exif, Tag::LensModel),
        exposure: fraction(exif, Tag::ExposureTime),
        aperture: number(exif, Tag::FNumber),
        focal: number(exif, Tag::FocalLength),
        iso: value(exif, Tag::PhotographicSensitivity)
            .and_then(|value| value.get_uint(0))
            .filter(|iso| *iso > 0),
        place: place(exif),
    }
}

fn value(exif: &Exif, tag: Tag) -> Option<&Value> {
    exif.get_field(tag, In::PRIMARY).map(|field| &field.value)
}

fn ascii(exif: &Exif, tag: Tag) -> Option<&[u8]> {
    match value(exif, tag)? {
        Value::Ascii(texts) => texts.first().map(Vec::as_slice),
        _ => None,
    }
}

/// A name: without the spaces some cameras fill it up with, and without what would break a line.
fn text(exif: &Exif, tag: Tag) -> Option<String> {
    let text = String::from_utf8_lossy(ascii(exif, tag)?);
    let shown: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(LONGEST_NAME)
        .collect();
    let shown = shown.trim();
    (!shown.is_empty()).then(|| shown.to_owned())
}

/// The camera's name: the model alone when it says its maker already (`Canon EOS R5`).
fn camera(maker: Option<String>, model: Option<String>) -> Option<String> {
    let (maker, model) = match (maker, model) {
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

fn taken(exif: &Exif, tag: Tag) -> Option<Taken> {
    let date = DateTime::from_ascii(ascii(exif, tag)?).ok()?;
    let sound = date.year >= 1800
        && (1..=12).contains(&date.month)
        && (1..=31).contains(&date.day)
        && date.hour < 24
        && date.minute < 60
        && date.second <= 60;
    sound.then_some(Taken {
        year: date.year,
        month: date.month,
        day: date.day,
        hour: date.hour,
        minute: date.minute,
        second: date.second,
    })
}

fn fraction(exif: &Exif, tag: Tag) -> Option<(u32, u32)> {
    match value(exif, tag)? {
        Value::Rational(values) => values
            .first()
            .filter(|value| value.num > 0 && value.denom > 0)
            .map(|value| (value.num, value.denom)),
        _ => None,
    }
}

fn number(exif: &Exif, tag: Tag) -> Option<f64> {
    fraction(exif, tag).map(|(above, below)| f64::from(above) / f64::from(below))
}

fn place(exif: &Exif) -> Option<(f64, f64)> {
    let north = degrees(exif, Tag::GPSLatitude, Tag::GPSLatitudeRef, b"S", 90.0)?;
    let east = degrees(exif, Tag::GPSLongitude, Tag::GPSLongitudeRef, b"W", 180.0)?;
    // Where a camera without a fix says it is.
    (north != 0.0 || east != 0.0).then_some((north, east))
}

/// Degrees, minutes and seconds as degrees, below zero when `side` says `below`.
fn degrees(exif: &Exif, tag: Tag, side: Tag, below: &[u8], most: f64) -> Option<f64> {
    let Value::Rational(parts) = value(exif, tag)? else {
        return None;
    };
    let mut degrees = 0.0;
    for (part, size) in parts.iter().zip([1.0, 60.0, 3600.0]) {
        if part.denom == 0 {
            return None;
        }
        degrees += part.to_f64() / size;
    }
    if parts.is_empty() || !(0.0..=most).contains(&degrees) {
        return None;
    }
    Some(if ascii(exif, side) == Some(below) {
        -degrees
    } else {
        degrees
    })
}
