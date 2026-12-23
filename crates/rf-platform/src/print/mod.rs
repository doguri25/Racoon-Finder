//! Printing of a document (PRD VIEW-05).
//!
//! - **Windows:** the system's dialog asks for the printer and the pages (`PrintDlgExW`), and the
//!   pages go there as pictures ([`print_pages`]).
//! - **macOS:** `PDFKit` prints a PDF file itself, with the system's sheet at the window
//!   ([`print_pdf`]).
//! - **Elsewhere** (Linux, which is for development): `io::ErrorKind::Unsupported`.
//!
//! A page is printed as large as it is, or smaller when the paper has no room for it: nothing is
//! cut off. It lies in the middle of what the printer reaches, and is turned when that makes it
//! larger. Its picture has at most [`FINEST`] dots to an inch, and comes in bands, so that a large
//! sheet is never in memory whole.

use std::io;

use crate::shell::Owner;

#[cfg(target_os = "macos")]
use self::macos as imp;
#[cfg(not(any(windows, target_os = "macos")))]
use self::other as imp;
#[cfg(windows)]
use self::windows as imp;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(windows, target_os = "macos")))]
mod other;
#[cfg(windows)]
mod windows;

/// What a system prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prints {
    /// Pictures of the pages, [`print_pages`] (Windows).
    Pages,
    /// A PDF file, [`print_pdf`] (macOS).
    Pdf,
    /// Nothing (Linux).
    Nothing,
}

/// What this system prints.
pub const PRINTS: Prints = imp::PRINTS;

/// The most dots to an inch a page is drawn with. A printer with more gets each several times.
pub const FINEST: u32 = 300;
/// The most pixels of a band, and the most on a side of the picture of a page.
const BAND: u32 = 12 * 1024 * 1024;
const LONGEST_SIDE: f64 = 16_000.0;
/// How many points there are to an inch.
const POINTS: f64 = 72.0;

/// What is to be printed.
#[derive(Clone, Copy, Debug)]
pub struct Wish<'a> {
    /// What the list of the printer calls it.
    pub title: &'a str,
    pub pages: usize,
    /// The page the user is at, counted from 0.
    pub current: usize,
}

/// What came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Printed {
    /// The user chose not to, or stopped it.
    Not,
    /// The pages are with the printer. Those in `blank` could not be drawn, and are empty or not
    /// whole.
    Pages { blank: Vec<usize> },
}

/// The part of the picture of a page, in its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

/// The pages of a document, counted from 0.
pub trait Pages {
    /// How large a page is, in points (1/72 inch).
    fn size(&self, page: usize) -> (f32, f32);
    /// The `part` of the page drawn with `scale` pixels to a point: rows of red, green, blue and a
    /// fourth byte that is not looked at. `None` for a page that cannot be drawn.
    fn picture(&mut self, page: usize, scale: f32, part: Part) -> Option<Vec<u8>>;
    /// `done` of `all` pages are printed: whether to go on.
    fn goes_on(&mut self, done: usize, all: usize) -> bool;
}

/// Asks the user for a printer and which pages to print, in the system's dialog over the window
/// `owner`, and prints them. It returns once the printer's list has them all.
///
/// Windows alone ([`PRINTS`]). Never on the window's own thread, which the dialog needs to go on;
/// `pages` is asked on the calling thread. `InvalidInput` for an owner without a window handle, and
/// `Unsupported` elsewhere.
pub fn print_pages(owner: Owner, wish: &Wish<'_>, pages: &mut dyn Pages) -> io::Result<Printed> {
    imp::print_pages(owner, wish, pages)
}

/// Asks the user in the system's sheet at the window `owner` how to print the PDF file in `bytes`,
/// which `password` opens when it is locked, and returns: the system goes on by itself.
///
/// macOS alone ([`PRINTS`]), on the main thread. `InvalidData` for a file the system does not open,
/// `InvalidInput` for an owner without a view, and `Unsupported` elsewhere.
pub fn print_pdf(
    owner: Owner,
    title: &str,
    bytes: &[u8],
    password: Option<&str>,
) -> io::Result<()> {
    imp::print_pdf(owner, title, bytes, password)
}

/// What a printer reaches of its paper: how many dots, and how many there are to an inch, across
/// and down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Paper {
    pub width: u32,
    pub height: u32,
    pub across: u32,
    pub down: u32,
}

/// A place on the paper, in dots of the printer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// How a page lies on the paper.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sheet {
    /// The top of the page is at the left of the paper.
    pub turned: bool,
    /// How many pixels its picture has to a point, and how many across and down.
    pub scale: f32,
    pub width: u32,
    pub height: u32,
    pub place: Place,
}

/// A part of the picture of a page, and where it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Band {
    pub part: Part,
    pub place: Place,
}

impl Sheet {
    /// How a page of `size` points lies on `paper`; `None` when there is nothing of one of them.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "within bounds by the clamps"
    )]
    pub fn of(size: (f32, f32), paper: Paper) -> Option<Sheet> {
        let inches = |side: f32| (side.is_finite() && side > 0.0).then(|| f64::from(side) / POINTS);
        let (wide, high) = (inches(size.0)?, inches(size.1)?);
        let Paper { across, down, .. } = paper;
        if paper.width == 0 || paper.height == 0 || across == 0 || down == 0 {
            return None;
        }
        let room = (
            f64::from(paper.width) / f64::from(across),
            f64::from(paper.height) / f64::from(down),
        );
        let fit = |wide: f64, high: f64| (room.0 / wide).min(room.1 / high).min(1.0);
        let (upright, on_side) = (fit(wide, high), fit(high, wide));
        // Not for a hair's breadth.
        let turned = on_side > upright * 1.01;
        let fit = if turned { on_side } else { upright };
        let dots = f64::from(across.min(down).min(FINEST)) * fit;
        let scale = (dots.min(LONGEST_SIDE / wide.max(high)) / POINTS) as f32;
        let pixels = |side: f32| (side * scale).round().clamp(1.0, 1e5) as u32;
        let (wide, high) = if turned { (high, wide) } else { (wide, high) };
        let dots = |inches: f64, to_inch: u32, most: u32| {
            let dots = (inches * fit * f64::from(to_inch)).round();
            dots.clamp(1.0, f64::from(most)) as u32
        };
        let width = dots(wide, across, paper.width);
        let height = dots(high, down, paper.height);
        Some(Sheet {
            turned,
            scale,
            width: pixels(size.0),
            height: pixels(size.1),
            place: Place {
                x: (paper.width - width) / 2,
                y: (paper.height - height) / 2,
                width,
                height,
            },
        })
    }

    /// The bands of the page, from the top of the paper to its foot.
    pub fn bands(&self) -> Vec<Band> {
        // Across and down the paper.
        let (long, rows) = if self.turned {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        let step = (BAND / long.max(1)).max(1);
        let place = self.place;
        let dot = |row: u32| {
            let dot = u64::from(row) * u64::from(place.height) / u64::from(rows.max(1));
            u32::try_from(dot).unwrap_or(place.height)
        };
        let mut bands = Vec::new();
        let mut start = 0;
        while start < rows {
            let end = rows.min(start.saturating_add(step));
            let part = if self.turned {
                Part {
                    left: self.width - end,
                    top: 0,
                    width: end - start,
                    height: self.height,
                }
            } else {
                Part {
                    left: 0,
                    top: start,
                    width: self.width,
                    height: end - start,
                }
            };
            let (from, to) = (dot(start), dot(end));
            let place = Place {
                y: place.y + from,
                height: to - from,
                ..place
            };
            // A printer with fewer dots than the picture has rows has none for some.
            if place.height > 0 {
                bands.push(Band { part, place });
            }
            start = end;
        }
        bands
    }
}

/// A picture as printers take it: three bytes to a pixel, blue first, and rows of whole fours of
/// bytes, the lowest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dib {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

impl Dib {
    /// The picture in `rgba`, which has the pixels of `part`, turned when the page is. `None` when
    /// it has another number of them.
    pub fn of(rgba: &[u8], part: Part, turned: bool) -> Option<Dib> {
        let side = |side: u32| usize::try_from(side).ok();
        let (wide, high) = (side(part.width)?, side(part.height)?);
        if wide == 0 || wide.checked_mul(high)?.checked_mul(4)? != rgba.len() {
            return None;
        }
        let (width, height) = if turned { (high, wide) } else { (wide, high) };
        let row = (width * 3).next_multiple_of(4);
        let mut bytes = Vec::with_capacity(row * height);
        for y in (0..height).rev() {
            let (first, step) = if turned {
                (wide - 1 - y, wide)
            } else {
                (y * wide, 1)
            };
            for x in 0..width {
                let at = (first + x * step) * 4;
                bytes.extend([rgba[at + 2], rgba[at + 1], rgba[at]]);
            }
            bytes.resize(bytes.len().next_multiple_of(4), 0);
        }
        let (width, height) = if turned {
            (part.height, part.width)
        } else {
            (part.width, part.height)
        };
        Some(Dib {
            width,
            height,
            bytes,
        })
    }
}

/// What takes the pages: a printer.
pub trait Press {
    fn paper(&self) -> Paper;
    fn begin_page(&mut self) -> io::Result<()>;
    /// `picture` goes to `place` on the paper, as large as that is.
    fn put(&mut self, picture: &Dib, place: Place) -> io::Result<()>;
    fn end_page(&mut self) -> io::Result<()>;
}

/// Prints the `chosen` pages of `pages` with `press`. A page that cannot be drawn stays empty, so
/// that the others come on the sides of the paper they would.
pub fn print_with(
    press: &mut dyn Press,
    chosen: &[usize],
    pages: &mut dyn Pages,
) -> io::Result<Printed> {
    let paper = press.paper();
    let mut blank = Vec::new();
    for (done, page) in chosen.iter().copied().enumerate() {
        if !pages.goes_on(done, chosen.len()) {
            return Ok(Printed::Not);
        }
        press.begin_page()?;
        if !put_page(press, paper, page, pages)? {
            blank.push(page);
        }
        press.end_page()?;
    }
    if pages.goes_on(chosen.len(), chosen.len()) {
        Ok(Printed::Pages { blank })
    } else {
        Ok(Printed::Not)
    }
}

/// Whether the page is on the paper.
fn put_page(
    press: &mut dyn Press,
    paper: Paper,
    page: usize,
    pages: &mut dyn Pages,
) -> io::Result<bool> {
    let Some(sheet) = Sheet::of(pages.size(page), paper) else {
        return Ok(false);
    };
    for Band { part, place } in sheet.bands() {
        let picture = pages.picture(page, sheet.scale, part);
        let picture = picture.and_then(|rgba| Dib::of(&rgba, part, sheet.turned));
        let Some(picture) = picture else {
            return Ok(false);
        };
        press.put(&picture, place)?;
    }
    Ok(true)
}

/// The pages, counted from 0, that `ranges` of page numbers name, in their order, of a document
/// that has `count`.
pub fn named(ranges: &[(u32, u32)], count: usize) -> Vec<usize> {
    let number = |number: u32| usize::try_from(number).unwrap_or(usize::MAX);
    let mut pages = Vec::new();
    for (from, to) in ranges {
        let (first, last) = (
            number(*from.min(to)).max(1),
            number(*from.max(to)).min(count),
        );
        pages.extend((first..=last).map(|number| number - 1));
    }
    pages
}
