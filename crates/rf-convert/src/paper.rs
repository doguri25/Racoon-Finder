//! Pictures put into one PDF file, a page for each.
//!
//! The file is written as it goes, so that no more than one of the pictures is in memory. A photo that is
//! a JPEG is put in as it is, which loses nothing and takes no time, and turned by the page. Any other is
//! packed without loss.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufWriter, Write};

use image::metadata::Orientation;
use rf_preview::{PictureKind, Profile};

use crate::jpeg::{self, Jpeg};
use crate::picture::{self, LIMITS};
use crate::work::{Work, share};
use crate::{Kind, Made, NotMade, color, encode, whole};

/// How many pixels go on an inch of a page: enough for a printer, and a photo of a screen is as large as
/// it was there.
const PIXELS_TO_INCH: f64 = 150.0;
const POINTS_TO_INCH: f64 = 72.0;
/// The sides of an A4 page, in points: no page is larger.
const A4: (f64, f64) = (595.276, 841.89);
/// The shortest side that every program shows.
const LEAST: f64 = 3.0;

/// The file of the pictures of `work`. When one of them is why there is none, `blamed` is its place.
pub(crate) fn make(work: &mut Work<'_>, blamed: &mut usize) -> Result<Vec<Made>, NotMade> {
    let name = work.named(".pdf");
    let path = work.place(&name);
    let mut paper = Paper::new(BufWriter::new(File::create_new(&path)?))?;
    let count = work.sources.len();
    for (at, source) in work.sources.iter().enumerate() {
        *blamed = at;
        (work.tell)(share(at, count));
        if work.cancel.is_cancelled() {
            return Err(NotMade::Cancelled);
        }
        let bytes = whole::bytes(work, at, LIMITS.file)?;
        let kind = source.file_name().and_then(Kind::of_name);
        let kind = kind.ok_or(NotMade::Broken)?;
        if let Some(packed) = of_jpeg(&bytes) {
            paper.add(&packed)?;
            continue;
        }
        let photo = picture::read(&bytes, source, kind, None, work.cancel)?;
        drop(bytes);
        let size = (photo.pixels.width, photo.pixels.height);
        let (png, is_gray) = encode::png_on_white(&photo.pixels, work.cancel)?;
        drop(photo);
        paper.add(&of_png(&png, size, is_gray))?;
    }
    // What goes wrong from here on is the fault of none of them.
    *blamed = 0;
    paper.end()?;
    Ok(vec![Made::new(path, name)])
}

/// A picture packed the way a PDF file has it.
struct Packed<'a> {
    /// The bytes, one part after the other, and how they are packed, as a PDF file says it.
    parts: Vec<&'a [u8]>,
    about: String,
    /// The pixels as they are packed, and how they are turned to show.
    size: (u32, u32),
    turn: Orientation,
    is_gray: bool,
    /// The profile of its colors, when it is not that of every screen.
    profile: Option<Vec<u8>>,
}

/// The PDF file so far.
struct Paper<W> {
    to: W,
    /// How many bytes it has, and where each of its objects begins: the first two are written last.
    length: u64,
    places: Vec<u64>,
    pages: Vec<usize>,
}

/// The numbers of the objects that everything begins with, and of the one that has the pages.
const ROOT: usize = 1;
const PAGES: usize = 2;

impl<W: Write> Paper<W> {
    fn new(to: W) -> io::Result<Paper<W>> {
        let mut paper = Paper {
            to,
            length: 0,
            places: vec![0; PAGES],
            pages: Vec::new(),
        };
        // The second line shows that it is no text.
        paper.put(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")?;
        Ok(paper)
    }

    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.to.write_all(bytes)?;
        self.length += bytes.len() as u64;
        Ok(())
    }

    /// Writes an object of `parts`, called by `number`.
    fn object(&mut self, number: usize, parts: &[&[u8]]) -> io::Result<()> {
        self.places[number - 1] = self.length;
        self.put(format!("{number} 0 obj\n").as_bytes())?;
        for part in parts {
            self.put(part)?;
        }
        self.put(b"\nendobj\n")
    }

    /// Writes `parts` as an object with what `about` says of them, and gives its number.
    fn stream(&mut self, about: &str, parts: &[&[u8]]) -> io::Result<usize> {
        self.places.push(0);
        let number = self.places.len();
        let length: usize = parts.iter().map(|part| part.len()).sum();
        let begin = format!("<< {about} /Length {length} >>\nstream\n");
        let mut all = vec![begin.as_bytes()];
        all.extend(parts);
        all.push(b"\nendstream");
        self.object(number, &all)?;
        Ok(number)
    }

    /// A page that shows `shown`.
    fn add(&mut self, shown: &Packed<'_>) -> io::Result<()> {
        let plain = if shown.is_gray {
            "/DeviceGray"
        } else {
            "/DeviceRGB"
        };
        let colors = match &shown.profile {
            Some(profile) => {
                let about = format!("/N 3 /Alternate {plain}");
                let number = self.stream(&about, &[profile])?;
                format!("[/ICCBased {number} 0 R]")
            }
            None => plain.to_owned(),
        };
        let (width, height) = shown.size;
        let about = format!(
            "/Type /XObject /Subtype /Image /Width {width} /Height {height} \
             /ColorSpace {colors} /BitsPerComponent 8 {}",
            shown.about
        );
        let picture = self.stream(&about, &shown.parts)?;
        let page = page_of(shown.size, shown.turn);
        let turn = matrix(shown.turn, page);
        let drawing = format!("q {turn} cm /P Do Q");
        let drawing = self.stream("", &[drawing.as_bytes()])?;
        self.places.push(0);
        let number = self.places.len();
        let (across, down) = (number_of(page.0), number_of(page.1));
        let text = format!(
            "<< /Type /Page /Parent {PAGES} 0 R /MediaBox [0 0 {across} {down}] \
             /Resources << /XObject << /P {picture} 0 R >> >> /Contents {drawing} 0 R >>"
        );
        self.object(number, &[text.as_bytes()])?;
        self.pages.push(number);
        Ok(())
    }

    fn end(mut self) -> io::Result<()> {
        let mut pages = String::new();
        for page in &self.pages {
            // Writing into a text never fails.
            let _ = write!(pages, "{page} 0 R ");
        }
        let count = self.pages.len();
        let pages = format!("<< /Type /Pages /Count {count} /Kids [{pages}] >>");
        self.object(PAGES, &[pages.as_bytes()])?;
        let root = format!("<< /Type /Catalog /Pages {PAGES} 0 R >>");
        self.object(ROOT, &[root.as_bytes()])?;

        let begins = self.length;
        let count = self.places.len() + 1;
        // Each line of it has twenty bytes.
        let mut table = format!("xref\n0 {count}\n0000000000 65535 f \n");
        for place in &self.places {
            let _ = writeln!(table, "{place:010} 00000 n ");
        }
        let _ = write!(
            table,
            "trailer\n<< /Size {count} /Root {ROOT} 0 R >>\nstartxref\n{begins}\n%%EOF\n"
        );
        self.put(table.as_bytes())?;
        self.to.flush()
    }
}

/// A number as a PDF file has it.
fn number_of(number: f64) -> String {
    // One that is 0 has no sign then.
    let text = format!("{:.3}", number + 0.0);
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// How large the page of a picture of `size` pixels is that shows turned by `turn`, in points.
fn page_of(size: (u32, u32), turn: Orientation) -> (f64, f64) {
    let points = |pixels: u32| f64::from(pixels) * POINTS_TO_INCH / PIXELS_TO_INCH;
    let (mut across, mut down) = (points(size.0), points(size.1));
    if is_quarter(turn) {
        (across, down) = (down, across);
    }
    let most = if across > down { (A4.1, A4.0) } else { A4 };
    let part = (most.0 / across).min(most.1 / down).min(1.0);
    ((across * part).max(LEAST), (down * part).max(LEAST))
}

fn is_quarter(turn: Orientation) -> bool {
    matches!(
        turn,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    )
}

/// What puts a picture on all of a page of `across` × `down` points, turned by `turn`: the six numbers say
/// where its lower side goes, its left side, and its corner between them.
fn matrix(turn: Orientation, (across, down): (f64, f64)) -> String {
    let (lower, left, corner) = match turn {
        Orientation::NoTransforms => ((across, 0.0), (0.0, down), (0.0, 0.0)),
        Orientation::FlipHorizontal => ((-across, 0.0), (0.0, down), (across, 0.0)),
        Orientation::Rotate180 => ((-across, 0.0), (0.0, -down), (across, down)),
        Orientation::FlipVertical => ((across, 0.0), (0.0, -down), (0.0, down)),
        Orientation::Rotate90FlipH => ((0.0, -down), (-across, 0.0), (across, down)),
        Orientation::Rotate90 => ((0.0, -down), (across, 0.0), (0.0, down)),
        Orientation::Rotate270FlipH => ((0.0, down), (across, 0.0), (0.0, 0.0)),
        Orientation::Rotate270 => ((0.0, down), (-across, 0.0), (across, 0.0)),
    };
    [lower.0, lower.1, left.0, left.1, corner.0, corner.1]
        .map(number_of)
        .join(" ")
}

/// The pixels in `png`, which is what a PNG has them packed as: a PDF file knows the same way.
fn of_png(png: &[u8], size: (u32, u32), is_gray: bool) -> Packed<'_> {
    let mut parts = Vec::new();
    let mut rest = &png[8..];
    // Each part has its length, its name, what is in it and a checksum.
    while let Some((length, after)) = rest.split_first_chunk::<4>() {
        let length = u32::from_be_bytes(*length) as usize;
        let Some((name, after)) = after.split_first_chunk::<4>() else {
            break;
        };
        let Some((part, after)) = after.split_at_checked(length) else {
            break;
        };
        if name == b"IDAT" {
            parts.push(part);
        }
        rest = after.get(4..).unwrap_or_default();
    }
    let (width, colors) = (size.0, if is_gray { 1 } else { 3 });
    Packed {
        parts,
        about: format!(
            "/Filter /FlateDecode /DecodeParms << /Predictor 15 /Colors {colors} \
             /BitsPerComponent 8 /Columns {width} >>"
        ),
        size,
        turn: Orientation::NoTransforms,
        is_gray,
        profile: None,
    }
}

/// The JPEG in `bytes` as it is, when every program that shows a PDF file reads such a one: of gray, or of
/// red, green and blue as they mostly are. What else is in the file, as where it was taken, a small
/// picture or a video behind it, is left out.
fn of_jpeg(bytes: &[u8]) -> Option<Packed<'_>> {
    let Jpeg {
        parts,
        size,
        is_gray,
    } = jpeg::parts(bytes)?;
    let pixels = u64::from(size.0) * u64::from(size.1);
    if pixels == 0 || pixels > LIMITS.pixels {
        return None;
    }
    let turn = picture::turn_of(bytes).unwrap_or(Orientation::NoTransforms);
    let profile = match rf_preview::profile(bytes, PictureKind::Jpeg, LIMITS) {
        Some(Profile::Icc(icc)) if !is_gray => {
            let is_other = color::to_srgb(&Profile::Icc(icc.clone())).is_some();
            is_other.then_some(icc)
        }
        _ => None,
    };
    Some(Packed {
        parts,
        about: "/Filter /DCTDecode".to_owned(),
        size,
        turn,
        is_gray,
        profile,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_no_larger_than_a4_and_no_picture_is_drawn_out() {
        let none = Orientation::NoTransforms;
        for (size, turn, page) in [
            ((150, 300), none, (72.0, 144.0)),
            ((3000, 1500), none, (841.89, 420.945)),
            ((3000, 1500), Orientation::Rotate90, (420.945, 841.89)),
            ((1500, 1500), none, (595.276, 595.276)),
            ((65_000, 1), none, (841.89, 3.0)),
            ((1, 1), none, (3.0, 3.0)),
        ] {
            let found = page_of(size, turn);
            let near = |found: f64, wanted: f64| (found - wanted).abs() < 0.01;
            assert!(near(found.0, page.0) && near(found.1, page.1), "{found:?}");
        }
    }

    #[test]
    fn a_number_is_short() {
        for (number, text) in [
            (0.0, "0"),
            (-0.0, "0"),
            (-841.89, "-841.89"),
            (72.0, "72"),
            (100.0, "100"),
            (0.1239, "0.124"),
        ] {
            assert_eq!(number_of(number), text);
        }
    }
}
