//! How the pages of a PDF file lie in the viewer (VIEW-05): under each other or in pairs, how large
//! they are, and what of them is on the screen.
//!
//! Lengths on a page are points (1/72 inch), those on the screen are logical pixels. Where a page
//! is, is counted in `f64` from the top of all pages: ten thousand of them are higher than an `f32`
//! can tell to the pixel. Only places relative to the screen leave this module.

use std::ops::{Range, RangeInclusive};
use std::sync::Arc;

use rf_preview::pdf::{PageSize, Place, pixels_of};

use crate::settings::PdfZoom;

/// Logical pixels to a point at 100 %.
const ACTUAL: f64 = 96.0 / 72.0;
/// The gap over, under and beside the pages, and between the two of a pair.
const GAP: f64 = 12.0;
const SPINE: f64 = 4.0;
/// How large pages show: 1 is 100 %.
pub const ZOOMS: RangeInclusive<f64> = 0.1..=8.0;
/// The same for pages that are to fit the window.
const FITS: RangeInclusive<f64> = 0.01..=8.0;
/// The sizes that the keys and buttons go through.
const STEPS: [f64; 19] = [
    0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0,
    8.0,
];
/// How much of the screen stays when it moves on by one.
const OVERLAP: f64 = 40.0;

/// How large the pages show. Where they are to fit the window each row does by itself: a wide page
/// among others is as wide as they are, and not cut off.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Fit {
    /// As wide as the window.
    #[default]
    Width,
    /// Whole.
    Page,
    /// All by one number of [`ZOOMS`].
    Zoom(f64),
}

impl From<PdfZoom> for Fit {
    fn from(zoom: PdfZoom) -> Fit {
        match zoom {
            PdfZoom::Width => Fit::Width,
            PdfZoom::Page => Fit::Page,
            PdfZoom::Percent(percent) => Fit::Zoom(f64::from(percent) / 100.0),
        }
    }
}

impl From<Fit> for PdfZoom {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "one of ZOOMS"
    )]
    fn from(fit: Fit) -> PdfZoom {
        match fit {
            Fit::Width => PdfZoom::Width,
            Fit::Page => PdfZoom::Page,
            // A page that was made smaller than that to fit is one of them again next time.
            Fit::Zoom(zoom) => {
                let zoom = zoom.clamp(*ZOOMS.start(), *ZOOMS.end());
                PdfZoom::Percent((zoom * 100.0).round() as u16)
            }
        }
    }
}

/// The room the pages have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub width: f64,
    pub height: f64,
    /// The pixels of the screen to a logical one.
    pub dots: f64,
}

/// A part of the screen, from the top left corner of the room.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A place on a page, in points from its top left corner; it may lie beside the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub page: usize,
    pub x: f32,
    pub y: f32,
}

/// Pages that lie beside each other.
#[derive(Clone, Copy, Debug)]
struct Row {
    first: usize,
    count: usize,
    /// How large they show: 1 is 100 %.
    zoom: f64,
    /// How far it is from the top of all pages, and its size, with what is between the pages.
    top: f64,
    width: f64,
    height: f64,
}

impl Row {
    /// Logical pixels to a point.
    fn scale(&self) -> f64 {
        self.zoom * ACTUAL
    }
}

/// Where something was along a page that changed its size.
#[derive(Clone, Copy)]
enum Along {
    Before(f64),
    Within(f64),
    After(f64),
}

impl Along {
    fn of(at: f64, from: f64, long: f64) -> Along {
        if at < from {
            Along::Before(from - at)
        } else if at > from + long {
            Along::After(at - from - long)
        } else {
            Along::Within((at - from) / long)
        }
    }

    fn at(self, from: f64, long: f64) -> f64 {
        match self {
            Along::Before(gap) => from - gap,
            Along::Within(share) => from + share * long,
            Along::After(gap) => from + long + gap,
        }
    }
}

/// The pages of a file on the screen.
#[derive(Clone, Debug)]
pub struct Sheet {
    sizes: Arc<[PageSize]>,
    pairs: bool,
    rows: Vec<Row>,
    /// How wide and how high all of them are, with the gaps around them.
    breadth: f64,
    length: f64,
    fit: Fit,
    room: Room,
    /// How far the screen is from the top and the left of all pages, to a part of a pixel: else
    /// steps smaller than that would never add up to one.
    top: f64,
    left: f64,
    /// The page that is read: the one that was gone to, or the one in the middle of the screen.
    current: usize,
}

impl Sheet {
    pub fn new(sizes: Arc<[PageSize]>, fit: Fit, pairs: bool, room: Room) -> Sheet {
        let mut sheet = Sheet {
            sizes,
            pairs,
            rows: Vec::new(),
            breadth: 0.0,
            length: 0.0,
            fit,
            room,
            top: 0.0,
            left: 0.0,
            current: 0,
        };
        sheet.lay();
        if let Some(row) = sheet.rows.first().copied() {
            // One that is too wide shows from its left side.
            sheet.left = if sheet.has_room(row) {
                (sheet.breadth - room.width) / 2.0
            } else {
                sheet.exact(row.first).x - GAP
            };
        }
        sheet.settle();
        sheet
    }

    /// Puts the pages into rows, as large as [`Fit`] asks for now.
    fn lay(&mut self) {
        self.rows.clear();
        (self.breadth, self.length) = (0.0, GAP);
        let mut first = 0;
        while first < self.sizes.len() {
            // The first page is the cover: the ones after it face each other.
            let count = if self.pairs && first > 0 { 2 } else { 1 };
            let end = (first + count).min(self.sizes.len());
            let pages = &self.sizes[first..end];
            let width: f64 = pages.iter().map(|page| f64::from(page.width)).sum();
            let height = pages.iter().map(|page| f64::from(page.height));
            let height = height.fold(0.0, f64::max);
            let spine = if pages.len() > 1 { SPINE } else { 0.0 };
            let zoom = self.zoom_for(width, height, spine);
            let row = Row {
                first,
                count: pages.len(),
                zoom,
                top: self.length,
                width: width * zoom * ACTUAL + spine,
                height: height * zoom * ACTUAL,
            };
            self.breadth = self.breadth.max(row.width + 2.0 * GAP);
            self.length += row.height + GAP;
            self.rows.push(row);
            first = end;
        }
    }

    /// How large a row shows that is so many points wide and high, with `spine` between its pages.
    fn zoom_for(&self, width: f64, height: f64, spine: f64) -> f64 {
        let wide = (self.room.width - 2.0 * GAP - spine) / (width * ACTUAL);
        let high = (self.room.height - 2.0 * GAP) / (height * ACTUAL);
        match self.fit {
            Fit::Width => wide.clamp(*FITS.start(), *FITS.end()),
            Fit::Page => wide.min(high).clamp(*FITS.start(), *FITS.end()),
            Fit::Zoom(zoom) => zoom,
        }
    }

    pub fn pages(&self) -> usize {
        self.sizes.len()
    }

    pub fn size(&self, page: usize) -> PageSize {
        self.sizes[page]
    }

    pub fn room(&self) -> Room {
        self.room
    }

    pub fn fit(&self) -> Fit {
        self.fit
    }

    /// How large the page that is read shows: 1 is 100 %.
    pub fn zoom(&self) -> f64 {
        let row = self.rows.get(self.row_of(self.current));
        row.map_or(1.0, |row| row.zoom)
    }

    pub fn pairs(&self) -> bool {
        self.pairs
    }

    /// The page that is read.
    pub fn current(&self) -> usize {
        self.current
    }

    /// Logical pixels to a point of `page`.
    fn scale(&self, page: usize) -> f64 {
        self.rows[self.row_of(page)].scale()
    }

    /// Pixels of the screen to a point: how `page` is drawn.
    #[expect(clippy::cast_possible_truncation, reason = "a size, not a place")]
    pub fn drawn_scale(&self, page: usize) -> f32 {
        (self.scale(page) * self.room.dots) as f32
    }

    // --- Where the pages are --------------------------------------------------------------------

    fn row_of(&self, page: usize) -> usize {
        let row = if self.pairs { page.div_ceil(2) } else { page };
        row.min(self.rows.len().saturating_sub(1))
    }

    /// How far the screen can go down, and to the right.
    fn farthest(&self) -> (f64, f64) {
        let down = (self.length - self.room.height).max(0.0);
        (down, (self.breadth - self.room.width).max(0.0))
    }

    /// The row at `y` from the top of the screen, or the nearest one.
    fn row_at(&self, y: f64) -> usize {
        let y = y + self.top - self.lead();
        // Half of the gap belongs to each of the rows beside it.
        let before = self.rows.partition_point(|row| row.top - GAP / 2.0 <= y);
        before.saturating_sub(1)
    }

    /// The room over pages that are lower than the screen, all together.
    fn lead(&self) -> f64 {
        ((self.room.height - self.length) / 2.0).max(0.0)
    }

    /// Where `page` is, to a part of a pixel.
    fn exact(&self, page: usize) -> Area {
        self.from(page, self.left, self.top)
    }

    /// `at` on a whole pixel of the screen.
    fn whole(&self, at: f64) -> f64 {
        (at * self.room.dots).round() / self.room.dots
    }

    /// Where `page` is when the screen moves by whole pixels: else the pages would move against
    /// each other by one as they round.
    fn stepped(&self, page: usize) -> Area {
        self.from(page, self.whole(self.left), self.whole(self.top))
    }

    /// Where `page` is on a screen that is at `left` and `top` of all pages.
    fn from(&self, page: usize, left: f64, top: f64) -> Area {
        let row = self.rows[self.row_of(page)];
        let scale = row.scale();
        let size = self.sizes[page];
        let middle = self.breadth.max(self.room.width) / 2.0 - left;
        let mut x = middle - row.width / 2.0;
        if page > row.first {
            x += f64::from(self.sizes[row.first].width) * scale + SPINE;
        }
        Area {
            x,
            y: self.lead() + row.top - top,
            width: f64::from(size.width) * scale,
            height: f64::from(size.height) * scale,
        }
    }

    /// Where `page` is, on whole pixels of the screen: a picture that is moved by a part of one is
    /// blurred.
    pub fn area(&self, page: usize) -> Area {
        let at = self.stepped(page);
        let dots = self.room.dots;
        let (width, height) = pixels_of(self.sizes[page], self.drawn_scale(page));
        Area {
            x: self.whole(at.x),
            y: self.whole(at.y),
            width: f64::from(width) / dots,
            height: f64::from(height) / dots,
        }
    }

    /// The pages on the screen, whole or in part, of which more than a pixel shows.
    pub fn visible(&self) -> Range<usize> {
        if self.rows.is_empty() {
            return 0..0;
        }
        let first = self.rows[self.row_at(GAP / 2.0 + 1.0)];
        let last = self.rows[self.row_at(self.room.height - GAP / 2.0 - 1.0)];
        first.first..(last.first + last.count).max(first.first + first.count)
    }

    /// The pages of `count` rows after the one with `page`, or before it.
    pub fn beside(&self, page: usize, count: usize, back: bool) -> Range<usize> {
        let row = self.row_of(page);
        let rows = if back {
            row.saturating_sub(count)..row
        } else {
            row + 1..(row + 1 + count).min(self.rows.len())
        };
        let rows = self.rows.get(rows).unwrap_or_default();
        let end = |row: &Row| row.first + row.count;
        rows.first().map_or(0, |row| row.first)..rows.last().map_or(0, end)
    }

    /// The place on the nearest page at a point of the screen.
    #[expect(clippy::cast_possible_truncation, reason = "a place on a page")]
    pub fn spot(&self, x: f64, y: f64) -> Option<Spot> {
        let row = *self.rows.get(self.row_at(y))?;
        let second = row.count > 1 && x >= self.exact(row.first + 1).x - SPINE / 2.0;
        let page = row.first + usize::from(second);
        let (area, scale) = (self.exact(page), self.scale(page));
        Some(Spot {
            page,
            x: ((x - area.x) / scale) as f32,
            y: ((y - area.y) / scale) as f32,
        })
    }

    /// Whether `spot` lies on its page, and not beside it.
    pub fn has(&self, spot: Spot) -> bool {
        let size = self.sizes[spot.page];
        (0.0..size.width).contains(&spot.x) && (0.0..size.height).contains(&spot.y)
    }

    /// Where `place` of `page` is on the screen.
    pub fn placed(&self, page: usize, place: Place) -> Area {
        let (area, scale) = (self.stepped(page), self.scale(page));
        let long = |from: f32, to: f32| f64::from(to - from) * scale;
        Area {
            x: area.x + f64::from(place.left) * scale,
            y: area.y + f64::from(place.top) * scale,
            width: long(place.left, place.right),
            height: long(place.top, place.bottom),
        }
    }

    // --- Moving ---------------------------------------------------------------------------------

    /// Keeps the screen within the pages.
    fn settle(&mut self) {
        let (down, right) = self.farthest();
        self.top = self.top.clamp(0.0, down);
        self.left = self.left.clamp(0.0, right);
    }

    /// Moves the screen by pixels, down and to the right.
    pub fn move_by(&mut self, x: f64, y: f64) {
        let before = self.top;
        self.top += y;
        self.left += x;
        self.settle();
        if self.top.to_bits() != before.to_bits() {
            self.current = self.middle();
        }
    }

    /// The page in the middle of the screen; the first one and the last one where it ends.
    fn middle(&self) -> usize {
        if self.rows.is_empty() || self.top <= 0.0 {
            return 0;
        }
        if self.top >= self.farthest().0 {
            return self.rows[self.rows.len() - 1].first;
        }
        self.rows[self.row_at(self.room.height / 2.0)].first
    }

    /// Whether the page that is read is wider than the screen, with the one beside it.
    pub fn is_wide(&self) -> bool {
        let row = self.rows.get(self.row_of(self.current));
        row.is_some_and(|row| !self.has_room(*row))
    }

    /// The next screen, or the one before: the next row, where a whole one fits.
    pub fn move_screen(&mut self, back: bool) {
        let row = self.row_of(self.current);
        let fits = |row: &Row| row.height + 2.0 * GAP <= self.room.height + 1.0;
        if self.rows.get(row).is_some_and(fits) && self.fit == Fit::Page {
            return self.move_row(back);
        }
        let step = (self.room.height - OVERLAP).max(OVERLAP);
        self.move_by(0.0, if back { -step } else { step });
    }

    /// The top of the next row, or of the one before; of this one first, when it is out of sight.
    pub fn move_row(&mut self, back: bool) {
        if self.rows.is_empty() {
            return;
        }
        let row = self.row_of(self.current);
        let hidden = self.rows[row].top - GAP < self.top - 1.0;
        let to = match back {
            true if hidden => row,
            true => row.saturating_sub(1),
            false => (row + 1).min(self.rows.len() - 1),
        };
        self.go_to(self.rows[to].first, None);
    }

    /// Whether the screen is as wide as `row`.
    fn has_room(&self, row: Row) -> bool {
        row.width + 2.0 * GAP <= self.room.width + 1.0
    }

    /// Brings `page` on the screen sideways: all of its row when that has room there, else the
    /// page from its left side, unless as much of it shows as can.
    fn center(&mut self, page: usize) {
        let row = self.rows[self.row_of(page)];
        if self.has_room(row) {
            let left = self.exact(row.first).x;
            if left < 0.0 || left + row.width > self.room.width {
                self.left = (self.breadth - self.room.width) / 2.0;
            }
            return;
        }
        let area = self.exact(page);
        let seen = (area.x + area.width).min(self.room.width) - area.x.max(0.0);
        if seen + 1.0 < area.width.min(self.room.width - 2.0 * GAP) {
            self.left += area.x - GAP;
        }
    }

    /// Goes to `page`, or to a place `down` it, in points.
    pub fn go_to(&mut self, page: usize, down: Option<f32>) {
        if self.sizes.is_empty() {
            return;
        }
        let page = page.min(self.sizes.len() - 1);
        let size = self.sizes[page];
        let down = f64::from(down.unwrap_or(0.0).clamp(0.0, size.height));
        let row = self.rows[self.row_of(page)];
        self.top = row.top + down * row.scale() - GAP;
        self.center(page);
        self.settle();
        self.current = page;
    }

    /// The place on the page at the top of the screen, in its middle: where the reading goes on
    /// when the pages are laid anew.
    pub fn place(&self) -> Option<Spot> {
        self.spot(self.room.width / 2.0, GAP)
    }

    /// Goes to `spot`, which was the [`Sheet::place`] of another sheet, where `current` was read.
    pub fn go_back(&mut self, spot: Spot, current: usize) {
        if self.sizes.is_empty() {
            return;
        }
        let page = spot.page.min(self.sizes.len() - 1);
        let (area, scale) = (self.exact(page), self.scale(page));
        self.left += area.x + f64::from(spot.x) * scale - self.room.width / 2.0;
        self.top += area.y + f64::from(spot.y) * scale - GAP;
        self.settle();
        self.current = current;
        self.stay_read();
    }

    /// The page in the middle of the screen is read when the one that was is not on it any more.
    fn stay_read(&mut self) {
        if !self.visible().contains(&self.current) {
            self.current = self.middle();
        }
    }

    /// Brings `place` of `page` on the screen, when some of it is not.
    pub fn show(&mut self, page: usize, place: Place) {
        let at = self.placed(page, place);
        let near = OVERLAP.min(self.room.height / 4.0);
        if at.y < near || at.y + at.height > self.room.height - near {
            self.top += at.y - self.room.height / 3.0;
        }
        if at.x < 0.0 || at.x + at.width > self.room.width {
            self.left += at.x + (at.width - self.room.width) / 2.0;
        }
        self.settle();
        self.current = page;
    }

    /// Where the screen is among the pages, from 0 to 1, and how much of them it shows.
    pub fn bar(&self) -> (f64, f64) {
        let (down, _) = self.farthest();
        if down <= 0.0 {
            return (0.0, 1.0);
        }
        (self.top / down, self.room.height / self.length)
    }

    pub fn bar_to(&mut self, at: f64) {
        let down = self.farthest().0;
        self.move_by(0.0, at.clamp(0.0, 1.0) * down - self.top);
    }

    /// The same sideways.
    pub fn bar_across(&self) -> (f64, f64) {
        let (_, right) = self.farthest();
        if right <= 0.5 {
            return (0.0, 1.0);
        }
        (self.left / right, self.room.width / self.breadth)
    }

    pub fn bar_across_to(&mut self, at: f64) {
        let right = self.farthest().1;
        self.move_by(at.clamp(0.0, 1.0) * right - self.left, 0.0);
    }

    // --- Sizes ----------------------------------------------------------------------------------

    /// Changes the size of the pages by `change`; what is at the point `about` of the screen stays
    /// there.
    fn keep(&mut self, about: (f64, f64), change: impl FnOnce(&mut Sheet)) {
        let Some(spot) = self.spot(about.0, about.1) else {
            return change(self);
        };
        let before = self.exact(spot.page);
        let across = Along::of(about.0, before.x, before.width);
        let down = Along::of(about.1, before.y, before.height);
        change(self);
        let after = self.exact(spot.page);
        self.left += across.at(after.x, after.width) - about.0;
        self.top += down.at(after.y, after.height) - about.1;
        self.settle();
        self.stay_read();
    }

    /// The pages have `room` from now on; what is at the top stays there.
    pub fn set_room(&mut self, room: Room) {
        if room != self.room {
            self.keep((self.room.width / 2.0, 0.0), |sheet| {
                sheet.room = room;
                sheet.lay();
            });
        }
    }

    /// The pages show by `fit`; what is at `about` stays there, or in the middle of the screen.
    pub fn set_fit(&mut self, fit: Fit, about: Option<(f64, f64)>) {
        let middle = (self.room.width / 2.0, self.room.height / 2.0);
        self.fit = fit;
        self.keep(about.unwrap_or(middle), Sheet::lay);
        if fit == Fit::Page {
            self.go_to(self.current, None);
        }
    }

    /// The next size of the steps, or the one before.
    pub fn step(&mut self, larger: bool) {
        let zoom = self.zoom();
        // Not one that looks the same.
        let other = |step: &&f64| (**step / zoom - 1.0).abs() > 0.01;
        let next = if larger {
            STEPS.iter().filter(other).find(|step| **step > zoom)
        } else {
            let mut steps = STEPS.iter().rev().filter(other);
            steps.find(|step| **step < zoom)
        };
        if let Some(zoom) = next {
            self.set_fit(Fit::Zoom(*zoom), None);
        }
    }

    /// Larger or smaller by `times`, about a point of the screen.
    pub fn zoom_by(&mut self, times: f64, about: (f64, f64)) {
        // Of the page there: where they are to fit, each has its own.
        let row = self.rows.get(self.row_at(about.1));
        let zoom = row.map_or(1.0, |row| row.zoom);
        // A page may have been made smaller than that to fit.
        let zoom = (zoom * times).clamp(ZOOMS.start().min(zoom), *ZOOMS.end());
        self.set_fit(Fit::Zoom(zoom), Some(about));
    }

    /// Shows the pages in pairs, or under each other; the page that is read stays.
    pub fn set_pairs(&mut self, pairs: bool) {
        if pairs == self.pairs || self.sizes.is_empty() {
            return;
        }
        let (page, middle) = (self.current, self.room.width / 2.0);
        let before = self.exact(page);
        let down = Along::of(0.0, before.y, before.height);
        let across = Along::of(middle, before.x, before.width);
        self.pairs = pairs;
        self.lay();
        let after = self.exact(page);
        self.top += down.at(after.y, after.height);
        self.left += across.at(after.x, after.width) - middle;
        self.settle();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Room = Room {
        width: 800.0,
        height: 600.0,
        dots: 1.0,
    };

    fn sizes(count: usize, size: (f32, f32)) -> Arc<[PageSize]> {
        let (width, height) = size;
        vec![PageSize { width, height }; count].into()
    }

    /// `count` sheets of 600 by 750 points at 100 %: 800 by 1000 pixels.
    fn sheet(count: usize) -> Sheet {
        Sheet::new(sizes(count, (600.0, 750.0)), Fit::Zoom(1.0), false, ROOM)
    }

    #[track_caller]
    fn near(a: f64, b: f64, by: f64) {
        assert!((a - b).abs() <= by, "{a} is not {b}");
    }

    #[test]
    fn ten_thousand_pages_keep_their_places() {
        let mut sheet = sheet(10_000);
        assert_eq!(sheet.visible(), 0..1);
        for page in [0, 1, 4999, 9998] {
            sheet.go_to(page, None);
            assert_eq!(sheet.current(), page);
            near(sheet.area(page).y, GAP, 0.001);
            near(sheet.area(page).height, 1000.0, 0.001);
            assert_eq!(sheet.visible(), page..page + 1);
            // A pixel is a pixel, however far down.
            let next = sheet.area(page + 1).y;
            sheet.move_by(0.0, 1.0);
            near(sheet.area(page).y, GAP - 1.0, 0.001);
            near(sheet.area(page + 1).y, next - 1.0, 0.001);
        }
        sheet.go_to(usize::MAX, None);
        assert_eq!((sheet.current(), sheet.visible()), (9999, 9999..10_000));
        near(sheet.area(9999).y, GAP, 0.001);
        sheet.bar_to(1.0);
        assert_eq!((sheet.current(), sheet.visible()), (9999, 9999..10_000));
        near(sheet.area(9999).y + 1000.0, 600.0 - GAP, 0.001);
        assert_eq!(sheet.bar(), (1.0, 600.0 / (10_000.0 * 1012.0 + GAP)));
        let spot = sheet.spot(400.0, 300.0).expect("a page");
        assert_eq!(spot.page, 9999);
        near(f64::from(spot.x), (400.0 - GAP) * 0.75, 0.01);
        near(f64::from(spot.y), (1000.0 - 288.0) * 0.75, 0.01);
    }

    #[test]
    fn zooming_keeps_the_place_under_the_pointer() {
        for dots in [1.0, 1.5, 2.0] {
            for pairs in [false, true] {
                let mut sheet = Sheet::new(
                    sizes(30, (600.0, 750.0)),
                    Fit::Width,
                    pairs,
                    Room { dots, ..ROOM },
                );
                sheet.go_to(10, Some(200.0));
                sheet.zoom_by(3.0, (400.0, 300.0));
                for times in [1.1, 1.1, 1.4, 1.0 / 1.3, 1.0 / 1.1, 1.0 / 1.2] {
                    let about = (300.0, 250.0);
                    let before = sheet.spot(about.0, about.1).expect("a page");
                    sheet.zoom_by(times, about);
                    let after = sheet.spot(about.0, about.1).expect("a page");
                    assert_eq!(after.page, before.page);
                    near(f64::from(after.x), f64::from(before.x), 0.6);
                    near(f64::from(after.y), f64::from(before.y), 0.6);
                }
            }
        }
    }

    #[test]
    fn two_pages_stand_beside_each_other_after_the_cover() {
        let mut sizes = sizes(6, (300.0, 300.0)).to_vec();
        sizes[2].width = 150.0;
        let fit = Fit::Zoom(0.75);
        let mut sheet = Sheet::new(sizes.into(), fit, true, ROOM);
        assert_eq!(sheet.visible(), 0..3);
        // The cover is alone, in the middle.
        near(sheet.area(0).x, 250.0, 0.001);
        let (left, right) = (sheet.area(1), sheet.area(2));
        near(left.x + left.width + SPINE, right.x, 0.001);
        near(left.x, 800.0 - right.x - right.width, 0.001);
        near(left.y, right.y, 0.001);
        let at = |x: f64| sheet.spot(x, left.y + 10.0).expect("a page").page;
        assert_eq!((at(0.0), at(left.x + 5.0), at(right.x + 1.0)), (1, 1, 2));
        assert_eq!(at(799.0), 2);
        assert_eq!(sheet.beside(2, 1, false), 3..5);
        assert_eq!(sheet.beside(2, 5, false), 3..6);
        assert_eq!(sheet.beside(4, 1, true), 1..3);
        assert_eq!(sheet.beside(0, 1, true), 0..0);
        assert_eq!(sheet.beside(5, 1, false), 0..0);
        sheet.move_row(false);
        assert_eq!(sheet.current(), 1);
        // The page that is read stays when each has a row of its own again.
        sheet.go_to(4, None);
        sheet.set_pairs(false);
        assert_eq!(sheet.current(), 4);
        near(sheet.area(4).y, sheet.area(3).y + 300.0 + GAP, 0.001);
        assert!(sheet.visible().contains(&4));
    }

    #[test]
    fn the_pages_are_as_wide_as_the_window_or_whole() {
        let mut sheet = Sheet::new(sizes(5, (600.0, 750.0)), Fit::Width, false, ROOM);
        near(sheet.area(0).width, 800.0 - 2.0 * GAP, 1.0);
        assert!(!sheet.is_wide());
        sheet.go_to(2, Some(300.0));
        let before = sheet.spot(400.0, 0.0).expect("a page");
        sheet.set_room(Room {
            width: 500.0,
            ..ROOM
        });
        near(sheet.area(2).width, 500.0 - 2.0 * GAP, 1.0);
        let after = sheet.spot(250.0, 0.0).expect("a page");
        assert_eq!(after.page, before.page);
        near(f64::from(after.y), f64::from(before.y), 1.2);
        sheet.set_fit(Fit::Page, None);
        near(sheet.area(2).height, 600.0 - 2.0 * GAP, 1.0);
        near(sheet.area(2).y, GAP, 1.0);
        // The steps go on from what the window made of it.
        assert!(sheet.zoom() < 0.6 && sheet.zoom() > 0.5);
        sheet.step(true);
        assert_eq!(sheet.fit(), Fit::Zoom(0.67));
        sheet.step(false);
        assert_eq!(sheet.fit(), Fit::Zoom(0.5));
        for _ in 0..30 {
            sheet.step(true);
        }
        assert_eq!(sheet.fit(), Fit::Zoom(8.0));
        assert!(sheet.is_wide());
        for _ in 0..30 {
            sheet.zoom_by(0.5, (10.0, 10.0));
        }
        assert_eq!(sheet.fit(), Fit::Zoom(0.1));
        // A page that is lower than the window is in its middle.
        let one = Sheet::new(sizes(1, (600.0, 75.0)), Fit::Zoom(1.0), false, ROOM);
        near(one.area(0).y, 250.0, 0.001);
        assert_eq!((one.bar(), one.visible()), ((0.0, 1.0), 0..1));
    }

    /// One page lies on its side, and one is a receipt.
    fn mixed(fit: Fit, pairs: bool) -> Sheet {
        let mut sizes = sizes(8, (600.0, 750.0)).to_vec();
        (sizes[3].width, sizes[3].height) = (750.0, 600.0);
        (sizes[6].width, sizes[6].height) = (150.0, 400.0);
        Sheet::new(sizes.into(), fit, pairs, ROOM)
    }

    #[test]
    fn every_page_fits_by_itself() {
        for pairs in [false, true] {
            let mut sheet = mixed(Fit::Width, pairs);
            for page in 0..8 {
                sheet.go_to(page, None);
                assert!(!sheet.is_wide());
                let row = sheet.rows[sheet.row_of(page)];
                near(row.width, 800.0 - 2.0 * GAP, 0.001);
                near(sheet.area(row.first).x, GAP, 1.0);
            }
            sheet.set_fit(Fit::Page, None);
            for page in 0..8 {
                sheet.go_to(page, None);
                let row = sheet.rows[sheet.row_of(page)];
                assert!(row.height <= 600.0 - 2.0 * GAP + 0.001, "{row:?}");
                assert!(row.width <= 800.0 - 2.0 * GAP + 0.001, "{row:?}");
                near(
                    sheet.area(row.first).y,
                    if page < 7 {
                        GAP
                    } else {
                        600.0 - GAP - row.height
                    },
                    1.0,
                );
            }
        }
        // What is read stays as the pages get one size.
        let mut sheet = mixed(Fit::Width, false);
        sheet.go_to(4, Some(100.0));
        let before = sheet.spot(400.0, 300.0).expect("a page");
        sheet.zoom_by(1.5, (400.0, 300.0));
        let after = sheet.spot(400.0, 300.0).expect("a page");
        assert_eq!((before.page, after.page), (4, 4));
        near(before.x.into(), after.x.into(), 1.0);
        near(before.y.into(), after.y.into(), 1.0);
        assert!(
            sheet
                .rows
                .iter()
                .all(|row| (row.zoom - sheet.zoom()).abs() < 1e-9)
        );
    }

    #[test]
    fn a_page_narrower_than_the_others_is_in_the_middle() {
        // The one on its side is wider than the window, the others are not.
        let mut sheet = mixed(Fit::Zoom(0.9), false);
        sheet.go_to(3, None);
        assert!(sheet.is_wide());
        sheet.go_to(0, None);
        assert!(!sheet.is_wide());
        near(sheet.area(0).x, 40.0, 1.0);
        // One that is in sight whole stays where it was put.
        sheet.bar_across_to(0.3);
        let put = sheet.area(0).x;
        near(put, 65.0, 1.0);
        sheet.go_to(1, None);
        near(sheet.area(1).x, put, 0.001);
        // Another one is brought to the middle.
        sheet.set_fit(Fit::Zoom(3.0), None);
        sheet.bar_across_to(1.0);
        assert!(sheet.area(6).x < 0.0);
        sheet.go_to(6, None);
        near(sheet.area(6).x, 100.0, 1.0);
        // One wider than the window shows from its left side at first.
        let wide = Sheet::new(sizes(2, (1200.0, 750.0)), Fit::Zoom(1.0), false, ROOM);
        near(wide.area(0).x, GAP, 1.0);
    }

    #[test]
    fn a_page_beside_the_screen_is_brought_on_it() {
        let mut sheet = Sheet::new(sizes(9, (600.0, 750.0)), Fit::Zoom(1.5), true, ROOM);
        for page in [1, 2, 4, 3, 0] {
            sheet.go_to(page, None);
            near(sheet.area(page).x, GAP, 1.0);
        }
        // Where the page is all over the screen, it stays.
        sheet.go_to(1, None);
        sheet.move_by(300.0, 0.0);
        sheet.go_to(3, None);
        near(sheet.area(3).x, GAP - 300.0, 1.0);
        // The page that is read stays, and not the one beside it.
        let mut sheet = Sheet::new(sizes(9, (600.0, 750.0)), Fit::Zoom(1.0), false, ROOM);
        for (page, pairs) in [(4, true), (5, false), (5, true)] {
            sheet.go_to(page, Some(100.0));
            let before = sheet.area(page);
            sheet.set_pairs(pairs);
            let after = sheet.area(page);
            assert_eq!(sheet.current(), page);
            near(after.x, before.x, 12.0);
            near(after.y, before.y, 1.0);
        }
    }

    #[test]
    fn small_steps_add_up() {
        let mut sheet = sheet(9);
        sheet.go_to(4, None);
        for _ in 0..100 {
            sheet.move_by(0.0, 0.3);
        }
        near(sheet.area(4).y, GAP - 30.0, 1.0);
        // As when two fingers go apart slowly.
        sheet.zoom_by(1.2, (400.0, 300.0));
        let about = (600.0, 330.0);
        let before = sheet.spot(about.0, about.1).expect("a page");
        for _ in 0..350 {
            sheet.zoom_by(1.002, about);
        }
        let after = sheet.spot(about.0, about.1).expect("a page");
        assert_eq!(after.page, before.page);
        near(after.x.into(), before.x.into(), 0.1);
        near(after.y.into(), before.y.into(), 0.1);
        // All pages move by the same.
        for step in 0..40 {
            let (first, next) = (sheet.area(4).y, sheet.area(5).y);
            sheet.move_by(0.0, 0.37 * f64::from(step));
            near(sheet.area(4).y - first, sheet.area(5).y - next, 0.001);
        }
    }

    #[test]
    fn the_page_that_is_read_is_on_the_screen() {
        let mut sheet = Sheet::new(sizes(9, (600.0, 750.0)), Fit::Zoom(0.3), false, ROOM);
        assert_eq!((sheet.current(), sheet.visible()), (0, 0..2));
        sheet.zoom_by(3.0, (400.0, 500.0));
        assert_eq!((sheet.current(), sheet.visible()), (1, 1..2));
        sheet.set_fit(Fit::Page, None);
        assert_eq!((sheet.current(), sheet.visible()), (1, 1..2));
    }

    #[test]
    fn a_page_that_fits_grows_from_the_size_it_has() {
        let mut sheet = mixed(Fit::Width, false);
        sheet.go_to(5, Some(700.0));
        // The receipt under it is much larger than the page that is read.
        assert_eq!(sheet.current(), 5);
        let about = (400.0, 500.0);
        assert_eq!(sheet.spot(about.0, about.1).expect("a page").page, 6);
        let zoom = sheet.rows[6].zoom;
        assert!(zoom > sheet.zoom() * 2.0);
        sheet.zoom_by(1.1, about);
        assert_eq!(sheet.fit(), Fit::Zoom(zoom * 1.1));
    }

    #[test]
    fn a_size_that_is_kept_is_one_there_is() {
        let kept = |zoom: f64| PdfZoom::from(Fit::Zoom(zoom));
        assert_eq!(kept(0.034), PdfZoom::Percent(10));
        assert_eq!(kept(1.254), PdfZoom::Percent(125));
        assert_eq!(kept(9.0), PdfZoom::Percent(800));
    }

    #[test]
    fn a_screen_and_a_page_are_gone_on() {
        let mut sheet = sheet(4);
        sheet.move_screen(false);
        near(sheet.area(0).y, GAP - 560.0, 0.001);
        sheet.move_screen(false);
        assert_eq!(sheet.current(), 1);
        sheet.move_screen(true);
        near(sheet.area(0).y, GAP - 560.0, 0.001);
        // Back first goes to the top of the page that is read.
        sheet.go_to(2, Some(300.0));
        sheet.move_row(true);
        assert_eq!(sheet.current(), 2);
        near(sheet.area(2).y, GAP, 0.001);
        sheet.move_row(true);
        assert_eq!(sheet.current(), 1);
        for _ in 0..9 {
            sheet.move_row(false);
        }
        assert_eq!(sheet.current(), 3);
        near(sheet.area(3).y, GAP, 0.001);
        // Whole pages are turned one by one.
        sheet.set_fit(Fit::Page, None);
        sheet.go_to(0, None);
        for page in 1..4 {
            sheet.move_screen(false);
            assert_eq!(sheet.current(), page);
        }
        sheet.move_screen(true);
        assert_eq!(sheet.current(), 2);
    }

    #[test]
    fn a_place_is_brought_on_the_screen() {
        let mut sheet = sheet(9);
        let place = Place {
            left: 100.0,
            top: 700.0,
            right: 160.0,
            bottom: 712.0,
        };
        sheet.show(5, place);
        assert_eq!(sheet.current(), 5);
        let at = sheet.placed(5, place);
        near(at.y, 200.0, 1.0);
        near(at.width, 80.0, 0.001);
        // What is in sight does not move.
        sheet.move_by(0.0, 30.0);
        let at = sheet.placed(5, place);
        sheet.show(5, place);
        assert_eq!(sheet.placed(5, place), at);
        sheet.set_fit(Fit::Zoom(8.0), None);
        sheet.show(1, place);
        let at = sheet.placed(1, place);
        assert!(at.x > 0.0 && at.x + at.width < 800.0, "{at:?}");
        assert!(at.y > 0.0 && at.y + at.height < 600.0, "{at:?}");
    }

    #[test]
    fn a_file_without_room_or_pages_harms_nothing() {
        let none = Room {
            width: 0.0,
            height: 0.0,
            dots: 1.0,
        };
        for (count, room) in [(0, ROOM), (3, none), (0, none)] {
            let mut sheet = Sheet::new(sizes(count, (600.0, 750.0)), Fit::Width, true, room);
            sheet.go_to(2, Some(3.0));
            sheet.move_by(5.0, 5.0);
            sheet.move_screen(false);
            sheet.move_row(true);
            sheet.step(true);
            sheet.zoom_by(2.0, (1.0, 1.0));
            sheet.set_pairs(false);
            sheet.set_fit(Fit::Page, None);
            sheet.bar_to(0.5);
            sheet.bar_across_to(0.5);
            assert!(sheet.visible().end <= count);
            assert_eq!(sheet.spot(0.0, 0.0).is_some(), count > 0);
        }
    }

    #[test]
    fn the_settings_keep_the_size() {
        for fit in [Fit::Width, Fit::Page, Fit::Zoom(0.33), Fit::Zoom(8.0)] {
            assert_eq!(Fit::from(PdfZoom::from(fit)), fit);
        }
        assert_eq!(PdfZoom::from(Fit::Zoom(1.2345)), PdfZoom::Percent(123));
    }
}
