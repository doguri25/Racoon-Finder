//! The picture of a folder: a box that is filled by one tile for each of its largest items, as large as
//! they are, and one for the rest. Nothing in here knows what the items are.
//!
//! The tiles are "squarified" (Bruls, Huizing and van Wijk): the largest come first, in rows along the
//! shorter side of what is left of the box, and a row ends when one more would make its tiles longer. So
//! they are as near to squares as they can be, which are the easiest to compare and to hit.

use std::cmp::Reverse;

/// How many items have a tile of their own.
pub const MOST_TILES: usize = 60;

/// The smallest tile of an item, in square pixels: nobody would see or hit a smaller one.
const LEAST_AREA: f64 = 16.0;

/// A part of the picture, in pixels from the top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tile {
    /// Which of the items it is. `None` is the rest, and comes last.
    pub item: Option<usize>,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The tiles of items that are as large as `sizes`, in any order, and of `beyond` more bytes that only the
/// tile of the rest stands for. They fill the box of `width` and `height`. What is empty has no tile, and
/// nothing has one when all is empty or there is no box.
///
/// The same sizes give the same tiles: of items that are as large the first comes first.
pub fn tiles(sizes: &[u64], beyond: u64, width: f32, height: f32) -> Vec<Tile> {
    let (width, height) = (f64::from(width), f64::from(height));
    let is_box = |side: f64| side.is_finite() && side > 0.0;
    let all = sizes.iter().map(|size| u128::from(*size)).sum::<u128>() + u128::from(beyond);
    if all == 0 || !is_box(width) || !is_box(height) {
        return Vec::new();
    }
    let scale = width * height / float(all);
    let (mut items, rest) = largest(sizes, beyond, scale);
    if let [alone] = rest.items[..]
        && beyond == 0
    {
        // Its name says more than that there is one more.
        items.push(alone);
    }
    let area = |item: &usize| float(u128::from(sizes[*item])) * scale;
    let mut areas: Vec<f64> = items.iter().map(area).collect();
    let mut items: Vec<Option<usize>> = items.into_iter().map(Some).collect();
    if rest.bytes > 0 && (beyond > 0 || rest.items.len() > 1) {
        areas.push(float(rest.bytes) * scale);
        items.push(None);
    }
    let mut tiles = Vec::with_capacity(items.len());
    lay(&areas, width, height, |at, [left, top, right, bottom]| {
        tiles.push(Tile {
            item: items[at],
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        });
    });
    tiles
}

/// What has no tile of its own.
struct Rest {
    /// Two at most: it is only asked whether there is one, or more.
    items: Vec<usize>,
    bytes: u128,
}

/// The items that have a tile of their own, the largest first, and the rest.
fn largest(sizes: &[u64], beyond: u64, scale: f64) -> (Vec<usize>, Rest) {
    let mut items: Vec<usize> = (0..sizes.len()).filter(|item| sizes[*item] > 0).collect();
    let order = |item: &usize| (Reverse(sizes[*item]), *item);
    let mut others = Vec::new();
    if items.len() > MOST_TILES {
        items.select_nth_unstable_by_key(MOST_TILES, order);
        others = items.split_off(MOST_TILES);
    }
    items.sort_unstable_by_key(order);
    let is_seen = |item: &usize| float(u128::from(sizes[*item])) * scale >= LEAST_AREA;
    let seen = items.partition_point(is_seen);
    others.extend(items.drain(seen..));
    let bytes = others
        .iter()
        .map(|item| u128::from(sizes[*item]))
        .sum::<u128>();
    others.truncate(2);
    let rest = Rest {
        items: others,
        bytes: bytes + u128::from(beyond),
    };
    (items, rest)
}

/// Fills the box with a tile for each of `areas`, which are as large together as it is, and tells `put` the
/// edges of each: left, top, right and bottom. Two tiles that touch have the same edge, to the last digit.
fn lay(areas: &[f64], width: f64, height: f64, mut put: impl FnMut(usize, [f32; 4])) {
    // What is left of the box.
    let (mut left, mut top) = (0.0, 0.0);
    let mut from = 0;
    while from < areas.len() {
        let (wide, high) = (width - left, height - top);
        let short = wide.min(high);
        let (row, sum) = row_of(&areas[from..], short);
        let is_last = from + row == areas.len();
        let long = wide.max(high);
        // The last row takes what is left, so that no digit lost on the way leaves a gap.
        let deep = if is_last || short <= 0.0 {
            long
        } else {
            (sum / short).min(long)
        };
        let mut done = 0.0;
        for (at, area) in areas.iter().enumerate().skip(from).take(row) {
            let start = short * (done / sum);
            done += area;
            let end = if at + 1 == from + row {
                short
            } else {
                short * (done / sum)
            };
            let edges = if wide >= high {
                [left, top + start, left + deep, top + end]
            } else {
                [left + start, top, left + end, top + deep]
            };
            put(at, edges.map(pixels));
        }
        if wide >= high {
            left += deep;
        } else {
            top += deep;
        }
        from += row;
    }
}

/// How many of `areas` go into one row along a side `short` long, and how large they are together.
fn row_of(areas: &[f64], short: f64) -> (usize, f64) {
    let mut sum = areas[0];
    let (mut least, mut most) = (sum, sum);
    let mut longest = longest_of(least, most, sum, short);
    let mut row = 1;
    for area in &areas[1..] {
        let (new_least, new_most) = (least.min(*area), most.max(*area));
        let new = longest_of(new_least, new_most, sum + area, short);
        if new > longest {
            break;
        }
        (least, most, longest) = (new_least, new_most, new);
        sum += area;
        row += 1;
    }
    (row, sum)
}

/// How many times longer than wide, or wider than long, the worst tile is of a row along `short` whose
/// areas are `sum` together, the smallest of them `least` and the largest `most`.
fn longest_of(least: f64, most: f64, sum: f64, short: f64) -> f64 {
    let (side, sum) = (short * short, sum * sum);
    (side * most / sum).max(sum / (side * least))
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a picture is not that exact: 53 bits are kept"
)]
fn float(bytes: u128) -> f64 {
    bytes as f64
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "the edges are in the box, whose sides were given so"
)]
fn pixels(edge: f64) -> f32 {
    edge as f32
}
