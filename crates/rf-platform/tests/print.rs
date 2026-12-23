//! How pages lie on paper, by a printer that is only a picture.

use std::io;

use rf_platform::print::{
    Band, Dib, Pages, Paper, Part, Place, Press, Printed, Sheet, named, print_with,
};

/// A4 in a printer of 600 dots to an inch, which reaches all but some millimetres at each edge.
const A4: Paper = Paper {
    width: 4760,
    height: 6812,
    across: 600,
    down: 600,
};
const A4_POINTS: (f32, f32) = (595.0, 842.0);

/// Whether `place` is in the middle of `paper`.
fn is_centred(place: Place, paper: Paper) -> bool {
    let left = paper.width - place.width;
    let top = paper.height - place.height;
    place.x == left / 2 && place.y == top / 2
}

#[test]
fn a_page_is_as_large_as_it_is_or_smaller() {
    // It would reach the edges of the paper, which the printer does not.
    let sheet = Sheet::of(A4_POINTS, A4).expect("it lies there");
    assert!(!sheet.turned);
    assert!(is_centred(sheet.place, A4));
    assert_eq!(sheet.place.width, 4760);
    let high = f64::from(sheet.place.width) * 842.0 / 595.0;
    assert!(
        (f64::from(sheet.place.height) - high).abs() < 2.0,
        "{sheet:?}"
    );
    // 300 dots to an inch of the paper.
    assert_eq!(sheet.width, 2380);

    // A label is not made larger, and not turned.
    for size in [(144.0, 72.0), (72.0, 144.0)] {
        let sheet = Sheet::of(size, A4).expect("it lies there");
        assert!(!sheet.turned && is_centred(sheet.place, A4));
        let place = sheet.place;
        let expected = if size.0 > size.1 {
            (1200, 600)
        } else {
            (600, 1200)
        };
        assert_eq!((place.width, place.height), expected);
    }

    // A page across the paper is turned, whichever way that lies.
    let across = Sheet::of((842.0, 595.0), A4).expect("it lies there");
    assert!(across.turned);
    assert_eq!(across.place, sheet.place);
    assert_eq!((across.width, across.height), (sheet.height, sheet.width));
    let on_side = Paper {
        width: A4.height,
        height: A4.width,
        ..A4
    };
    assert!(Sheet::of(A4_POINTS, on_side).expect("it lies there").turned);
}

#[test]
fn dots_that_are_not_square_do_not_stretch_a_page() {
    let paper = Paper {
        width: 2380,
        height: 6812,
        across: 300,
        down: 600,
    };
    let sheet = Sheet::of((288.0, 288.0), paper).expect("it lies there");
    assert_eq!((sheet.place.width, sheet.place.height), (1200, 2400));
    assert_eq!((sheet.width, sheet.height), (1200, 1200));
}

#[test]
fn nothing_lies_on_no_paper() {
    let none = [
        ((0.0, 842.0), A4),
        ((f32::NAN, 842.0), A4),
        ((f32::INFINITY, 842.0), A4),
        (A4_POINTS, Paper { width: 0, ..A4 }),
        (A4_POINTS, Paper { across: 0, ..A4 }),
    ];
    for (size, paper) in none {
        assert_eq!(Sheet::of(size, paper), None, "{size:?} {paper:?}");
    }
}

#[test]
fn the_bands_of_a_large_page_meet() {
    // A0 in a plotter.
    let paper = Paper {
        width: 19_866,
        height: 28_086,
        across: 600,
        down: 600,
    };
    for (size, turned) in [((2384.0, 3370.0), false), ((3370.0, 2384.0), true)] {
        let sheet = Sheet::of(size, paper).expect("it lies there");
        assert_eq!(sheet.turned, turned);
        let bands = sheet.bands();
        assert!(bands.len() > 5);
        let (mut y, mut rows) = (sheet.place.y, 0);
        for Band { part, place } in bands {
            assert!(part.width * part.height <= 12 * 1024 * 1024);
            assert_eq!((place.x, place.width), (sheet.place.x, sheet.place.width));
            assert_eq!(place.y, y);
            y += place.height;
            // The top of the paper has the right side of a page that is turned.
            let (from, long, whole) = if turned {
                let from = sheet.width - part.left - part.width;
                (
                    from,
                    part.width,
                    (part.top, part.height) == (0, sheet.height),
                )
            } else {
                (
                    part.top,
                    part.height,
                    (part.left, part.width) == (0, sheet.width),
                )
            };
            assert!(whole);
            assert_eq!(from, rows);
            rows += long;
        }
        assert_eq!(y, sheet.place.y + sheet.place.height);
        assert_eq!(rows, if turned { sheet.width } else { sheet.height });
    }
}

#[test]
fn a_picture_is_written_as_printers_take_it() {
    // Three across and two down: 1 2 3 above 4 5 6.
    let rgba: Vec<u8> = (1..=6).flat_map(|n| [n, 10 * n, 100, 255]).collect();
    let part = Part {
        left: 0,
        top: 0,
        width: 3,
        height: 2,
    };
    let pixel = |n: u8| [100, 10 * n, n];
    let row = |numbers: &[u8], padding: usize| {
        let mut row = numbers.iter().copied().flat_map(pixel).collect::<Vec<u8>>();
        row.resize(row.len() + padding, 0);
        row
    };
    let upright = Dib::of(&rgba, part, false).expect("a picture");
    assert_eq!((upright.width, upright.height), (3, 2));
    assert_eq!(
        upright.bytes,
        [row(&[4, 5, 6], 3), row(&[1, 2, 3], 3)].concat()
    );
    // Its top is at the left: 3 6 above 2 5 above 1 4.
    let turned = Dib::of(&rgba, part, true).expect("a picture");
    assert_eq!((turned.width, turned.height), (2, 3));
    let rows = [row(&[1, 4], 2), row(&[2, 5], 2), row(&[3, 6], 2)];
    assert_eq!(turned.bytes, rows.concat());

    assert_eq!(Dib::of(&rgba[1..], part, false), None);
    assert_eq!(Dib::of(&[], Part { width: 0, ..part }, false), None);
}

/// Paper of 60 by 80 dots, 72 to an inch.
struct Picture {
    pages: Vec<Vec<u8>>,
    open: bool,
}

const SMALL: Paper = Paper {
    width: 60,
    height: 80,
    across: 72,
    down: 72,
};

impl Press for Picture {
    fn paper(&self) -> Paper {
        SMALL
    }

    fn begin_page(&mut self) -> io::Result<()> {
        assert!(!self.open);
        self.open = true;
        self.pages.push(vec![b'.'; 60 * 80]);
        Ok(())
    }

    fn put(&mut self, picture: &Dib, place: Place) -> io::Result<()> {
        assert!(self.open);
        // As many dots as pixels here.
        assert_eq!((picture.width, picture.height), (place.width, place.height));
        let row = (picture.width as usize * 3).next_multiple_of(4);
        let page = self.pages.last_mut().expect("a page");
        for y in 0..picture.height as usize {
            for x in 0..picture.width as usize {
                let from_foot = picture.height as usize - 1 - y;
                let red = picture.bytes[from_foot * row + x * 3 + 2];
                page[(place.y as usize + y) * 60 + place.x as usize + x] = red;
            }
        }
        Ok(())
    }

    fn end_page(&mut self) -> io::Result<()> {
        assert!(self.open);
        self.open = false;
        Ok(())
    }
}

/// Pages with a letter in each quarter: a b above c d.
struct Quarters {
    sizes: Vec<(f32, f32)>,
    /// A page that cannot be drawn, and how many are printed at most.
    fails: Option<usize>,
    most: usize,
    told: Vec<(usize, usize)>,
}

impl Pages for Quarters {
    fn size(&self, page: usize) -> (f32, f32) {
        self.sizes[page]
    }

    fn picture(&mut self, page: usize, scale: f32, part: Part) -> Option<Vec<u8>> {
        if self.fails == Some(page) {
            return None;
        }
        let (width, height) = self.sizes[page];
        let mut rgba = Vec::new();
        for y in part.top..part.top + part.height {
            for x in part.left..part.left + part.width {
                let right = f64::from(x) >= f64::from(width * scale) / 2.0;
                let below = f64::from(y) >= f64::from(height * scale) / 2.0;
                let letter = b'a' + u8::from(right) + 2 * u8::from(below);
                rgba.extend([letter, 0, 0, 255]);
            }
        }
        Some(rgba)
    }

    fn goes_on(&mut self, done: usize, all: usize) -> bool {
        self.told.push((done, all));
        done < self.most
    }
}

fn printed(pages: &mut Quarters, chosen: &[usize]) -> (Printed, Vec<Vec<u8>>) {
    let mut press = Picture {
        pages: Vec::new(),
        open: false,
    };
    let printed = print_with(&mut press, chosen, pages).expect("it prints");
    assert!(!press.open);
    (printed, press.pages)
}

fn quarters(sizes: &[(f32, f32)]) -> Quarters {
    Quarters {
        sizes: sizes.to_vec(),
        fails: None,
        most: usize::MAX,
        told: Vec::new(),
    }
}

#[test]
fn pages_are_put_on_the_paper() {
    let mut pages = quarters(&[(60.0, 80.0), (80.0, 60.0), (20.0, 20.0)]);
    let (how, sheets) = printed(&mut pages, &[0, 1, 2]);
    assert_eq!(how, Printed::Pages { blank: Vec::new() });
    assert_eq!(pages.told, [(0, 3), (1, 3), (2, 3), (3, 3)]);
    let at = |sheet: usize, x: usize, y: usize| char::from(sheets[sheet][y * 60 + x]);
    let corners = |sheet: usize, left: usize, top: usize, right: usize, below: usize| {
        [
            at(sheet, left, top),
            at(sheet, right, top),
            at(sheet, left, below),
            at(sheet, right, below),
        ]
    };
    assert_eq!(corners(0, 0, 0, 59, 79), ['a', 'b', 'c', 'd']);
    // Its top is at the left of the paper.
    assert_eq!(corners(1, 0, 0, 59, 79), ['b', 'd', 'a', 'c']);
    // In the middle, and nothing around it.
    assert_eq!(corners(2, 20, 30, 39, 49), ['a', 'b', 'c', 'd']);
    assert_eq!(corners(2, 19, 29, 40, 50), ['.'; 4]);
}

#[test]
fn a_page_that_cannot_be_drawn_stays_empty() {
    let mut pages = quarters(&[(60.0, 80.0); 3]);
    pages.fails = Some(1);
    let (how, sheets) = printed(&mut pages, &[0, 1, 2]);
    assert_eq!(how, Printed::Pages { blank: vec![1] });
    assert_eq!(sheets.len(), 3);
    assert!(sheets[1].iter().all(|dot| *dot == b'.'));
    assert_eq!(sheets[0], sheets[2]);
}

#[test]
fn printing_stops_when_it_is_told_so() {
    for most in [0, 2, 3] {
        let mut pages = quarters(&[(60.0, 80.0); 3]);
        pages.most = most;
        let (how, sheets) = printed(&mut pages, &[0, 1, 2]);
        assert_eq!((how, sheets.len()), (Printed::Not, most));
    }
}

#[test]
fn pages_are_named_by_their_numbers() {
    assert_eq!(named(&[(1, 3), (7, 7)], 10), [0, 1, 2, 6]);
    // The other way round, and past the ends.
    assert_eq!(named(&[(4, 2), (0, 1), (9, 99)], 10), [1, 2, 3, 0, 8, 9]);
    assert_eq!(named(&[(11, 12)], 10).len(), 0);
    assert_eq!(named(&[], 10).len(), 0);
}
