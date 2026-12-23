//! The pictures of the pages in the PDF viewer (VIEW-05): which are wanted, and which are kept.
//!
//! A page is drawn whole at the size it shows, up to [`MOST_WHOLE`] pixels. Larger, it is drawn
//! whole at a smaller size, and what is on the screen, with some more around it, as a part of its
//! own over that. Until a picture comes, the one that was there shows in its place, stretched.

use std::collections::BTreeMap;
use std::ops::Range;

use rf_preview::pdf::{NoPage, PageSize, Part, pixels_of};
use slint::{Rgba8Pixel, SharedPixelBuffer};

use super::pdf_sheet::Area;

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// The most pixels of a page that is drawn whole at the size it shows, and the most on a side.
const MOST_WHOLE: f64 = 16.0 * 1024.0 * 1024.0;
const LONGEST_SIDE: f64 = 8192.0;
/// The most pixels of a page that is drawn whole at a smaller size.
const MOST_BEHIND: f64 = 4.0 * 1024.0 * 1024.0;
/// How wide a page is in the list of the pages, in logical pixels.
pub const SMALL_WIDTH: f64 = 110.0;
pub const SMALL_HEIGHT: f64 = 146.0;
/// The memory the pictures take at most.
pub const BUDGET: usize = 256 * 1024 * 1024;

/// What of a page is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Whole,
    /// What is on the screen of a large page, in pixels of the page.
    Part(Part),
    /// For the list of the pages.
    Small,
}

/// A picture that a worker draws.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drawing {
    pub page: usize,
    pub kind: Kind,
    /// Pixels of the screen to a point.
    pub scale: f32,
}

/// A picture of a page.
#[derive(Clone, Debug)]
pub struct Picture {
    pub pixels: Pixels,
    pub drawing: Drawing,
    /// Another one has another number.
    pub number: u64,
}

impl Picture {
    fn bytes(&self) -> usize {
        self.pixels.as_slice().len() * 4
    }
}

/// What there is of a page.
#[derive(Debug, Default)]
pub struct Held {
    pub whole: Option<Picture>,
    pub part: Option<Picture>,
    pub small: Option<Picture>,
    /// Why it does not show.
    pub trouble: Option<NoPage>,
    /// It shows, but parts of it at this scale cannot be drawn.
    no_part: Option<f32>,
    /// It has no small picture.
    no_small: bool,
}

impl Held {
    fn bytes(&self) -> usize {
        let all = [&self.whole, &self.part, &self.small];
        all.into_iter().flatten().map(Picture::bytes).sum()
    }
}

/// The pictures that are kept.
#[derive(Debug, Default)]
pub struct Pictures {
    held: BTreeMap<usize, Held>,
    numbers: u64,
}

impl Pictures {
    pub fn get(&self, page: usize) -> Option<&Held> {
        self.held.get(&page)
    }

    /// Whether `drawing` is there, or never will be.
    fn has(&self, drawing: &Drawing) -> bool {
        let Some(held) = self.held.get(&drawing.page) else {
            return false;
        };
        let is_same = |scale: f32| scale.to_bits() == drawing.scale.to_bits();
        let (picture, never) = match drawing.kind {
            Kind::Whole => (&held.whole, held.trouble.is_some()),
            Kind::Part(_) => {
                let never = held.no_part.is_some_and(is_same);
                (&held.part, never || held.trouble.is_some())
            }
            Kind::Small => (&held.small, held.no_small),
        };
        let same = |picture: &Picture| picture.drawing == *drawing;
        never || picture.as_ref().is_some_and(same)
    }

    /// What is to be drawn of `page`, which shows at `area` with `scale` pixels to a point; the
    /// screen has `room` logical pixels of `dots` each. Of a page beside the screen (`ahead`) no
    /// part is.
    pub fn wanted(
        &self,
        page: usize,
        size: PageSize,
        scale: f32,
        screen: &Screen,
        area: Option<Area>,
    ) -> Vec<Drawing> {
        let drawing = |kind, scale| Drawing { page, kind, scale };
        let behind = behind_scale(size, scale);
        let whole = drawing(Kind::Whole, behind.unwrap_or(scale));
        let mut wanted = vec![whole];
        if let Some(area) = area.filter(|_| behind.is_some()) {
            let held = self.held.get(&page).and_then(|held| held.part.as_ref());
            let seen = screen.seen(area);
            let covers = |picture: &&Picture| {
                picture.drawing.scale.to_bits() == scale.to_bits()
                    && matches!(picture.drawing.kind, Kind::Part(part) if covers(part, seen))
            };
            let part = held.filter(covers).map(|picture| picture.drawing);
            let part = part.or_else(|| {
                let part = screen.around(seen, pixels_of(size, scale))?;
                Some(drawing(Kind::Part(part), scale))
            });
            wanted.extend(part);
        }
        wanted.retain(|drawing| !self.has(drawing));
        wanted
    }

    /// The small picture of `page`, when it is not there.
    pub fn wanted_small(&self, page: usize, size: PageSize, dots: f64) -> Option<Drawing> {
        let drawing = Drawing {
            page,
            kind: Kind::Small,
            scale: small_scale(size, dots),
        };
        (!self.has(&drawing)).then_some(drawing)
    }

    /// A worker drew `drawing`, or could not.
    pub fn came(&mut self, drawing: Drawing, pixels: Result<Pixels, NoPage>) {
        let held = self.held.entry(drawing.page).or_default();
        self.numbers += 1;
        let pixels = match pixels {
            Ok(pixels) => pixels,
            Err(NoPage::Stopped) => return,
            Err(why) => {
                match drawing.kind {
                    Kind::Whole => {
                        (held.whole, held.part) = (None, None);
                        held.trouble = Some(why);
                    }
                    // The whole page shows on, less sharp.
                    Kind::Part(_) => held.no_part = Some(drawing.scale),
                    Kind::Small => held.no_small = true,
                }
                return;
            }
        };
        let place = match drawing.kind {
            Kind::Whole => &mut held.whole,
            Kind::Part(_) => &mut held.part,
            Kind::Small => &mut held.small,
        };
        *place = Some(Picture {
            pixels,
            drawing,
            number: self.numbers,
        });
    }

    /// Lets go what is farthest from the pages in `near`, until the rest takes `budget` at most;
    /// not those pages themselves, nor the small pictures of the pages in `listed`.
    pub fn let_go(&mut self, near: &Range<usize>, listed: &Range<usize>, budget: usize) {
        // A part of a page that is not on the screen is not looked at again.
        for (page, held) in &mut self.held {
            if !near.contains(page) {
                held.part = None;
            }
        }
        let mut bytes: usize = self.held.values().map(Held::bytes).sum();
        if bytes <= budget {
            return;
        }
        let far = |page: &usize| {
            let before = near.start.saturating_sub(*page);
            before.max((page + 1).saturating_sub(near.end))
        };
        let others = self
            .held
            .keys()
            .copied()
            .filter(|page| !near.contains(page));
        let mut others: Vec<usize> = others.collect();
        others.sort_unstable_by_key(|page| std::cmp::Reverse(far(page)));
        for page in others {
            if bytes <= budget {
                return;
            }
            let Some(held) = self.held.remove(&page) else {
                continue;
            };
            bytes -= held.bytes();
            if let Some(small) = held.small.filter(|_| listed.contains(&page)) {
                bytes += small.bytes();
                let held = Held {
                    small: Some(small),
                    ..Held::default()
                };
                self.held.insert(page, held);
            }
        }
    }
}

/// How the screen lies over the pages, for what is drawn of them.
#[derive(Clone, Copy, Debug)]
pub struct Screen {
    pub width: f64,
    pub height: f64,
    /// The pixels of the screen to a logical one.
    pub dots: f64,
}

impl Screen {
    /// What of a page at `area` is on the screen, in pixels of the page.
    fn seen(&self, area: Area) -> Part {
        let side = |from: f64, long: f64, room: f64| {
            let begin = (-from).clamp(0.0, long);
            let end = (room - from).clamp(0.0, long);
            (whole(begin * self.dots), whole((end - begin) * self.dots))
        };
        let (left, width) = side(area.x, area.width, self.width);
        let (top, height) = side(area.y, area.height, self.height);
        Part {
            left,
            top,
            width,
            height,
        }
    }

    /// `seen` with half of the screen around it, as far as the page of `size` pixels goes, and as
    /// far as that is not too much; `None` when nothing is seen.
    fn around(&self, seen: Part, size: (u32, u32)) -> Option<Part> {
        if seen.width == 0 || seen.height == 0 {
            return None;
        }
        let mut more = 0.5;
        loop {
            let side = |from: u32, long: u32, room: f64, all: u32| {
                let more = whole(room * self.dots * more);
                let begin = from.saturating_sub(more);
                let end = from.saturating_add(long).saturating_add(more).min(all);
                (begin, end.saturating_sub(begin))
            };
            let (left, width) = side(seen.left, seen.width, self.width, size.0);
            let (top, height) = side(seen.top, seen.height, self.height, size.1);
            if f64::from(width) * f64::from(height) <= 1.5 * MOST_WHOLE || more < 0.05 {
                let part = Part {
                    left,
                    top,
                    width,
                    height,
                };
                return (width > 0 && height > 0).then_some(part);
            }
            more /= 2.0;
        }
    }
}

fn covers(part: Part, seen: Part) -> bool {
    part.left <= seen.left
        && part.top <= seen.top
        && part.left + part.width >= seen.left + seen.width
        && part.top + part.height >= seen.top + seen.height
}

/// The bytes that the pictures of a page take which shows with `scale` pixels to a point.
pub fn bytes_of(size: PageSize, scale: f32) -> usize {
    let (width, height) = pixels_of(size, behind_scale(size, scale).unwrap_or(scale));
    let pixels = u64::from(width) * u64::from(height);
    usize::try_from(pixels.saturating_mul(4)).unwrap_or(usize::MAX)
}

/// How a page that is too large to be drawn whole at `scale` is drawn whole.
#[expect(clippy::cast_possible_truncation, reason = "a size, not a place")]
fn behind_scale(size: PageSize, scale: f32) -> Option<f32> {
    let (width, height) = pixels_of(size, scale);
    let (width, height) = (f64::from(width), f64::from(height));
    if width * height <= MOST_WHOLE && width.max(height) <= LONGEST_SIDE {
        return None;
    }
    let less = (MOST_BEHIND / (width * height)).sqrt();
    let less = less.min(LONGEST_SIDE / width.max(height));
    Some((f64::from(scale) * less) as f32)
}

/// How the small picture of a page of `size` is drawn: within its place in the list.
#[expect(clippy::cast_possible_truncation, reason = "a size, not a place")]
fn small_scale(size: PageSize, dots: f64) -> f32 {
    (small(size) * dots) as f32
}

fn small(size: PageSize) -> f64 {
    let wide = SMALL_WIDTH / f64::from(size.width);
    let high = SMALL_HEIGHT / f64::from(size.height);
    wide.min(high)
}

/// How wide and how high a page of `size` is in the list of the pages, in logical pixels.
pub fn small_size(size: PageSize) -> (f64, f64) {
    let scale = small(size);
    (
        f64::from(size.width) * scale,
        f64::from(size.height) * scale,
    )
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "within bounds by the clamp"
)]
fn whole(length: f64) -> u32 {
    length.round().clamp(0.0, 1e8) as u32
}

/// A picture on the screen, and what of it shows there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub area: Area,
    /// The first pixel that shows, and how many do.
    pub clip: Part,
}

/// Where `picture` of a page at `area` is on a screen of `width` by `height`. Of a large one only
/// what is on the screen is given: the software renderer counts pixels up to 32,767.
pub fn shown(picture: &Picture, area: Area, screen: &Screen) -> Shown {
    let (wide, high) = (picture.pixels.width(), picture.pixels.height());
    let whole_area = match picture.drawing.kind {
        Kind::Part(part) => {
            let dots = screen.dots;
            Area {
                x: area.x + f64::from(part.left) / dots,
                y: area.y + f64::from(part.top) / dots,
                width: f64::from(part.width) / dots,
                height: f64::from(part.height) / dots,
            }
        }
        Kind::Whole | Kind::Small => area,
    };
    let side = |from: f64, long: f64, room: f64, pixels: u32| {
        let all = f64::from(pixels.max(1));
        if long * screen.dots <= LONGEST_SIDE {
            return (0, pixels, from, long);
        }
        let begin = ((-from).clamp(0.0, long) / long * all).floor();
        let end = ((room - from).clamp(0.0, long) / long * all).ceil();
        let share = long / all;
        let clip = (whole(begin), whole(end - begin));
        (clip.0, clip.1, from + begin * share, (end - begin) * share)
    };
    let across = side(whole_area.x, whole_area.width, screen.width, wide);
    let down = side(whole_area.y, whole_area.height, screen.height, high);
    Shown {
        area: Area {
            x: across.2,
            y: down.2,
            width: across.3,
            height: down.3,
        },
        clip: Part {
            left: across.0,
            top: down.0,
            width: across.1,
            height: down.1,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: PageSize = PageSize {
        width: 600.0,
        height: 750.0,
    };
    const SCREEN: Screen = Screen {
        width: 800.0,
        height: 600.0,
        dots: 2.0,
    };

    /// The place of a page on the screen, `x` and `y` from its top left corner, with `scale` pixels
    /// to a point.
    fn at(x: f64, y: f64, scale: f32) -> Area {
        let (width, height) = pixels_of(SIZE, scale);
        Area {
            x,
            y,
            width: f64::from(width) / SCREEN.dots,
            height: f64::from(height) / SCREEN.dots,
        }
    }

    fn pixels(drawing: &Drawing) -> Pixels {
        let (width, height) = match drawing.kind {
            Kind::Part(part) => (part.width, part.height),
            Kind::Whole | Kind::Small => pixels_of(SIZE, drawing.scale),
        };
        Pixels::new(width, height)
    }

    fn come(pictures: &mut Pictures, drawings: &[Drawing]) {
        for drawing in drawings {
            pictures.came(*drawing, Ok(pixels(drawing)));
        }
    }

    /// A page that takes too much may still be small enough for the list, and the other way round.
    #[test]
    fn each_kind_of_picture_fails_by_itself() {
        let mut pictures = Pictures::default();
        let drawing = |kind, scale| Drawing {
            page: 0,
            kind,
            scale,
        };
        let small = pictures.wanted_small(0, SIZE, 2.0).expect("it is wanted");
        pictures.came(small, Ok(pixels(&small)));
        pictures.came(drawing(Kind::Whole, 2.0), Err(NoPage::TooMuch));
        let held = pictures.get(0).expect("the page");
        assert!(held.small.is_some() && held.trouble.is_some());
        let mut pictures = Pictures::default();
        pictures.came(small, Err(NoPage::Failed));
        assert_eq!(pictures.wanted_small(0, SIZE, 2.0), None);
        let whole = drawing(Kind::Whole, 2.0);
        let area = Some(at(0.0, 0.0, 2.0));
        assert_eq!(pictures.wanted(0, SIZE, 2.0, &SCREEN, area), [whole]);
    }

    #[test]
    fn a_page_is_wanted_once() {
        let mut pictures = Pictures::default();
        let wanted = pictures.wanted(3, SIZE, 2.0, &SCREEN, Some(at(0.0, 0.0, 2.0)));
        let whole = Drawing {
            page: 3,
            kind: Kind::Whole,
            scale: 2.0,
        };
        assert_eq!(wanted, [whole]);
        come(&mut pictures, &wanted);
        let again = |pictures: &Pictures, scale: f32| {
            let area = Some(at(0.0, 0.0, scale));
            pictures.wanted(3, SIZE, scale, &SCREEN, area)
        };
        assert_eq!(again(&pictures, 2.0), []);
        // At another size it is drawn anew, and the one there is stays until that comes.
        assert_eq!(again(&pictures, 2.5).len(), 1);
        assert!(pictures.get(3).is_some_and(|held| held.whole.is_some()));
        // One that cannot be drawn is not asked for again, one that was stopped is.
        pictures.came(whole, Err(NoPage::Stopped));
        assert_eq!(again(&pictures, 2.5).len(), 1);
        pictures.came(whole, Err(NoPage::TooMuch));
        assert_eq!(again(&pictures, 2.5), []);
        let held = pictures.get(3).expect("it is known");
        assert_eq!(
            (held.trouble, held.whole.is_none()),
            (Some(NoPage::TooMuch), true)
        );
        // The list of the pages has its own.
        let small = pictures.wanted_small(4, SIZE, 1.0).expect("wanted");
        let (width, height) = pixels_of(SIZE, small.scale);
        assert!(f64::from(width) <= SMALL_WIDTH && f64::from(height) <= SMALL_HEIGHT);
        come(&mut pictures, &[small]);
        assert_eq!(pictures.wanted_small(4, SIZE, 1.0), None);
    }

    #[test]
    fn a_large_page_is_drawn_where_it_shows() {
        let mut pictures = Pictures::default();
        // 12,000 by 15,000 pixels, of which the screen shows 1600 by 1200.
        let scale = 20.0;
        let wanted =
            |pictures: &Pictures, area| pictures.wanted(0, SIZE, scale, &SCREEN, Some(area));
        let first = wanted(&pictures, at(-2000.0, -3000.0, scale));
        let [whole, part] = first[..] else {
            panic!("{first:?}");
        };
        assert_eq!(whole.kind, Kind::Whole);
        let behind = pixels_of(SIZE, whole.scale);
        let behind = f64::from(behind.0) * f64::from(behind.1);
        assert!(behind < 1.01 * MOST_BEHIND && behind > 0.9 * MOST_BEHIND);
        // Half of the screen around what shows.
        let expected = Part {
            left: 4000 - 800,
            top: 6000 - 600,
            width: 3200,
            height: 2400,
        };
        assert_eq!((part.kind, part.scale), (Kind::Part(expected), scale));
        // A page beside the screen has no part.
        assert_eq!(pictures.wanted(0, SIZE, scale, &SCREEN, None), [whole]);
        come(&mut pictures, &first);
        // Within what is drawn nothing else is wanted; past it there is.
        assert_eq!(wanted(&pictures, at(-2300.0, -2800.0, scale)), []);
        let past = wanted(&pictures, at(-2500.0, -2800.0, scale));
        assert!(matches!(
            past[..],
            [Drawing {
                kind: Kind::Part(_),
                ..
            }]
        ));
        // At the corner of the page it ends with that.
        let corner = wanted(&pictures, at(0.0, 0.0, scale));
        let end = Part {
            left: 0,
            top: 0,
            width: 2400,
            height: 1800,
        };
        assert_eq!(corner[0].kind, Kind::Part(end));
        // A huge screen asks for less around it, and for no more than can be.
        let screen = Screen {
            width: 5000.0,
            height: 3000.0,
            dots: 1.0,
        };
        let area = at(-2000.0, -3000.0, scale);
        let wall = pictures.wanted(1, SIZE, scale, &screen, Some(area));
        let Kind::Part(part) = wall[1].kind else {
            panic!("{wall:?}");
        };
        assert!(f64::from(part.width) * f64::from(part.height) <= 1.5 * MOST_WHOLE);
        assert!(part.width >= 5000 && part.height >= 3000);
    }

    #[test]
    fn what_is_far_away_goes_first() {
        let mut pictures = Pictures::default();
        let drawing = |page, kind, scale| Drawing { page, kind, scale };
        // 600 by 750 pixels of four bytes, and 60 by 75.
        let (whole, small) = (600 * 750 * 4, 60 * 75 * 4);
        for page in 0..10 {
            let whole = drawing(page, Kind::Whole, 1.0);
            come(&mut pictures, &[whole, drawing(page, Kind::Small, 0.1)]);
        }
        let there = |pictures: &Pictures| {
            let whole = |held: &Held| u32::from(held.whole.is_some());
            let small = |held: &Held| u32::from(held.small.is_some());
            let both = |held: &Held| whole(held) * 10 + small(held);
            let all = (0..10).map(|page| pictures.get(page).map_or(0, both));
            all.collect::<Vec<u32>>()
        };
        let all = 10 * (whole + small);
        pictures.let_go(&(2..4), &(0..2), all);
        assert_eq!(there(&pictures), [11; 10]);
        pictures.let_go(&(2..4), &(0..2), 6 * (whole + small));
        assert_eq!(there(&pictures), [11, 11, 11, 11, 11, 11, 0, 0, 0, 0]);
        // Those of the list stay, and those on the screen.
        pictures.let_go(&(2..4), &(0..6), 0);
        assert_eq!(there(&pictures), [1, 1, 11, 11, 1, 1, 0, 0, 0, 0]);
        // A part goes with the page from the screen.
        let part = Kind::Part(Part {
            left: 0,
            top: 0,
            width: 5,
            height: 5,
        });
        come(&mut pictures, &[drawing(2, part, 9.0)]);
        pictures.let_go(&(3..4), &(0..0), all);
        assert!(pictures.get(2).is_some_and(|held| held.part.is_none()));
    }

    #[test]
    fn a_picture_lies_over_what_it_is_of() {
        let picture = |kind, scale| {
            let drawing = Drawing {
                page: 0,
                kind,
                scale,
            };
            Picture {
                pixels: pixels(&drawing),
                drawing,
                number: 1,
            }
        };
        // Whole, on a page that is small enough: all of it, stretched to the size of the page.
        let area = at(10.0, -300.0, 3.0);
        let stretched = shown(&picture(Kind::Whole, 2.0), area, &SCREEN);
        assert_eq!(stretched.area, area);
        assert_eq!((stretched.clip.width, stretched.clip.height), (1200, 1500));

        // Whole, behind the part of a page of 12,000 by 15,000 pixels: what is on the screen alone.
        let area = at(-2000.0, -3000.0, 20.0);
        let behind = shown(&picture(Kind::Whole, 3.0), area, &SCREEN);
        let Shown { area: seen, clip } = behind;
        assert!(seen.x <= 0.0 && seen.x > -4.0 && seen.y <= 0.0 && seen.y > -4.0);
        assert!(seen.x + seen.width >= 800.0 && seen.width < 808.0);
        assert!(seen.y + seen.height >= 600.0 && seen.height < 608.0);
        // Each pixel of it is as large as 20 / 3 of the screen.
        let wide = seen.width * SCREEN.dots / f64::from(clip.width);
        assert!((wide - 20.0 / 3.0).abs() < 0.01, "{wide}");

        // A part lies where it was cut out.
        let part = Part {
            left: 3200,
            top: 5400,
            width: 3200,
            height: 2400,
        };
        let part = shown(&picture(Kind::Part(part), 20.0), area, &SCREEN);
        let expected = Area {
            x: -400.0,
            y: -300.0,
            width: 1600.0,
            height: 1200.0,
        };
        assert_eq!(part.area, expected);
    }
}
