//! The part of a text file around the screen of the text viewer (VIEW-06), and where the screen is
//! on it.
//!
//! The rows are those the worker read last, some screens before and after what shows
//! ([`Sheet::put`]). The screen begins with a line of one of them ([`Sheet::top`]) and moves by
//! whole lines, so nothing needs the height of what is not held: a file of any length scrolls the
//! same, and the bar beside it goes by bytes.

use std::cell::OnceCell;
use std::ops::Range;

use rf_preview::text::Row;

use super::text_lines::{Laid, Widths};
use super::text_search::Point;

/// The room of the text.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Room {
    pub width: f32,
    pub height: f32,
    /// The size of the characters, and the height of a line.
    pub size: f32,
    pub line: f32,
}

/// A row that is held, and how it lies once that is asked for.
#[derive(Debug)]
struct Held {
    row: Row,
    laid: OnceCell<Laid>,
}

/// A line of the screen.
#[derive(Clone, Copy, Debug)]
pub struct Line<'a> {
    pub row: &'a Row,
    pub laid: &'a Laid,
    /// Which line of its row it is.
    pub line: usize,
}

/// Which line of which row that is held.
type At = (usize, usize);

/// The rows around the screen.
#[derive(Debug)]
pub struct Sheet {
    widths: Widths,
    room: Room,
    wraps: bool,
    rows: Vec<Held>,
    /// Where the text of the file begins and ends.
    file: Range<u64>,
    /// The first line of the screen: its row, and a byte of the row's text that is on it.
    top: At,
    /// How far the text is moved to the left.
    left: f32,
}

impl Sheet {
    pub fn new(widths: Widths, wraps: bool) -> Sheet {
        Sheet {
            widths,
            room: Room::default(),
            wraps,
            rows: Vec::new(),
            file: 0..0,
            top: (0, 0),
            left: 0.0,
        }
    }

    /// The rows from now on, of a file whose text is at `file`. The screen begins with the first.
    pub fn put(&mut self, rows: Vec<Row>, file: Range<u64>) {
        let held = |row| Held {
            row,
            laid: OnceCell::new(),
        };
        self.rows = rows.into_iter().map(held).collect();
        self.file = file;
        self.top = (0, 0);
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn file(&self) -> Range<u64> {
        self.file.clone()
    }

    /// The rows that are held.
    pub fn rows(&self) -> impl DoubleEndedIterator<Item = &Row> + ExactSizeIterator {
        self.rows.iter().map(|held| &held.row)
    }

    /// The text has `room` now, and whether that is another one. What is at the top stays there.
    pub fn set_room(&mut self, room: Room) -> bool {
        let changed = room != self.room;
        if changed {
            let same = room.width.to_bits() == self.room.width.to_bits() || !self.wraps;
            if !same || room.size.to_bits() != self.room.size.to_bits() {
                self.lay_anew();
            }
            // The same letters stay at the left edge.
            if self.room.size > 0.0 {
                self.left *= room.size / self.room.size;
            }
            self.room = room;
            self.settle();
        }
        changed
    }

    pub fn wraps(&self) -> bool {
        self.wraps
    }

    pub fn set_wraps(&mut self, wraps: bool) {
        self.wraps = wraps;
        self.left = 0.0;
        self.lay_anew();
        self.settle();
    }

    pub fn measure_anew(&mut self, widths: Widths) {
        self.widths = widths;
        self.lay_anew();
        self.settle();
    }

    /// How wide `text` is on one line, at the size of the text.
    pub fn width_of(&self, text: &str) -> f32 {
        Laid::new(text, &self.widths, self.room.size, None).width(0)
    }

    fn lay_anew(&mut self) {
        for held in &mut self.rows {
            held.laid.take();
        }
    }

    fn laid(&self, row: usize) -> &Laid {
        let held = &self.rows[row];
        held.laid.get_or_init(|| {
            let room = self.wraps.then_some(self.room.width);
            Laid::new(&held.row.text, &self.widths, self.room.size, room)
        })
    }

    /// How many whole lines the screen has.
    pub fn whole_lines(&self) -> usize {
        self.lines_of(self.room.height, f32::floor).max(1)
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a screen has few lines"
    )]
    fn lines_of(&self, height: f32, round: fn(f32) -> f32) -> usize {
        let lines = round(height / self.room.line.max(1.0));
        lines.clamp(0.0, 10_000.0) as usize
    }

    fn line_at(&self, (row, at): At) -> At {
        (row, self.laid(row).line_of(at))
    }

    /// The first line of the screen.
    fn first(&self) -> At {
        self.line_at(self.top)
    }

    fn begin_with(&mut self, (row, line): At) {
        self.top = (row, self.laid(row).span(line).start);
    }

    /// The line `count` lines from `from` on, or back, as far as rows are held.
    fn away(&self, from: At, count: usize, back: bool) -> At {
        let (mut row, mut line) = from;
        let mut left = count;
        loop {
            let here = if back {
                line
            } else {
                self.laid(row).count() - 1 - line
            };
            if left <= here {
                return (row, if back { line - left } else { line + left });
            }
            left -= here + 1;
            if back {
                let Some(before) = row.checked_sub(1) else {
                    return (0, 0);
                };
                row = before;
                line = self.laid(row).count() - 1;
            } else if row + 1 == self.rows.len() {
                return (row, self.laid(row).count() - 1);
            } else {
                (row, line) = (row + 1, 0);
            }
        }
    }

    /// The last line that is held.
    fn end(&self) -> At {
        let row = self.rows.len().saturating_sub(1);
        (row, self.laid(row).count() - 1)
    }

    /// Whether the end of the file is among the rows.
    fn has_end(&self) -> bool {
        let last = self.rows.last();
        last.is_none_or(|last| last.row.next >= self.file.end)
    }

    /// The screen does not begin after the line that has the end of the file at its foot.
    fn settle(&mut self) {
        if self.rows.is_empty() || !self.has_end() {
            return;
        }
        let lowest = self.away(self.end(), self.whole_lines() - 1, true);
        if self.first() > lowest {
            self.begin_with(lowest);
        }
    }

    /// Where the screen begins.
    pub fn top(&self) -> Point {
        let (row, at) = self.top;
        let start = self
            .rows
            .get(row)
            .map_or(self.file.start, |held| held.row.start);
        Point { row: start, at }
    }

    /// The row that is held with `point` in it, and where in its text that is.
    fn find(&self, point: Point) -> At {
        let after = self
            .rows
            .partition_point(|held| held.row.start <= point.row);
        let Some(row) = after.checked_sub(1) else {
            return (0, 0);
        };
        let row_of = &self.rows[row].row;
        let at = if row_of.start == point.row {
            point.at.min(row_of.text.len())
        } else if point.row >= row_of.next {
            row_of.text.len()
        } else {
            0
        };
        (row, at)
    }

    /// Whether the row of `point` is held.
    pub fn has(&self, point: Point) -> bool {
        let first = self.rows.first().map(|held| held.row.start);
        let end = self.rows.last().map(|held| held.row.next);
        first.is_some_and(|first| first <= point.row)
            && (end.is_some_and(|end| point.row < end) || self.has_end())
    }

    /// The screen begins with the line of `point`.
    pub fn stand_on(&mut self, point: Point) {
        if !self.rows.is_empty() {
            self.top = self.find(point);
            self.settle();
        }
    }

    /// The end of the file is at the foot of the screen.
    pub fn to_end(&mut self) {
        if !self.rows.is_empty() {
            let foot = self.away(self.end(), self.whole_lines() - 1, true);
            self.begin_with(foot);
        }
    }

    /// Whether the line of `point` is on the screen.
    pub fn shows(&self, point: Point) -> bool {
        if self.rows.is_empty() || !self.has(point) {
            return false;
        }
        let at = self.line_at(self.find(point));
        let first = self.first();
        at >= first && at <= self.away(first, self.whole_lines() - 1, false)
    }

    /// `point` is on the screen: a third from its top, when it was not there.
    pub fn show(&mut self, point: Point) {
        if self.rows.is_empty() {
            return;
        }
        let at = self.line_at(self.find(point));
        if !self.shows(point) {
            let top = self.away(at, self.whole_lines() / 3, true);
            self.begin_with(top);
            self.settle();
        }
        if !self.wraps {
            let x = self.laid(at.0).x_of(at.1, self.find(point).1);
            if x < self.left || x + 4.0 * self.room.size > self.left + self.room.width {
                self.left = (x - self.room.width / 3.0).max(0.0);
            }
        }
    }

    /// The screen moves `count` lines on, or back.
    pub fn move_by(&mut self, count: usize, back: bool) {
        if !self.rows.is_empty() {
            let top = self.away(self.first(), count, back);
            self.begin_with(top);
            self.settle();
        }
    }

    /// The text moves sideways by `x`, on when it is more than nothing, as far as a line of the
    /// screen goes; not when it is wrapped.
    pub fn move_sideways(&mut self, x: f32) {
        if !self.wraps {
            let most = (self.widest() - self.room.width / 2.0).max(0.0);
            // A shorter part of the file does not pull the text back.
            let most = if x > 0.0 {
                most.max(self.left)
            } else {
                f32::MAX
            };
            self.left = (self.left + x).clamp(0.0, most);
        }
    }

    /// The beginnings of the lines show.
    pub fn to_left_edge(&mut self) {
        self.left = 0.0;
    }

    pub fn left(&self) -> f32 {
        self.left
    }

    /// How wide the text's room is.
    pub fn width(&self) -> f32 {
        self.room.width
    }

    /// How large the characters are.
    pub fn size(&self) -> f32 {
        self.room.size
    }

    pub fn line_height(&self) -> f32 {
        self.room.line
    }

    /// How long the longest line of the screen is.
    fn widest(&self) -> f32 {
        let widths = self.lines().map(|line| line.laid.width(line.line));
        widths.fold(0.0, f32::max)
    }

    /// The lines of the screen, from the top; the last may show in part.
    pub fn lines(&self) -> impl Iterator<Item = Line<'_>> {
        let count = self.lines_of(self.room.height, f32::ceil);
        let mut at = (!self.rows.is_empty()).then(|| self.first());
        std::iter::from_fn(move || {
            let (row, line) = at?;
            at = if line + 1 < self.laid(row).count() {
                Some((row, line + 1))
            } else {
                (row + 1 < self.rows.len()).then_some((row + 1, 0))
            };
            Some(Line {
                row: &self.rows[row].row,
                laid: self.laid(row),
                line,
            })
        })
        .take(count)
    }

    /// The place between two characters that is nearest to a point of the text's room: before its
    /// left edge, the beginning of the line; under the last line, the end of the text.
    pub fn point_at(&self, x: f32, y: f32) -> Point {
        self.point(x, y, Laid::at_of)
    }

    /// The character a point of the text's room is on, or the nearest one in its line.
    pub fn character_at(&self, x: f32, y: f32) -> Point {
        self.point(x, y, Laid::character_at)
    }

    fn point(&self, x: f32, y: f32, of: fn(&Laid, usize, f32) -> usize) -> Point {
        if self.rows.is_empty() {
            return Point::default();
        }
        let down = self.lines_of(y.max(0.0), f32::floor);
        let mut lines = self.lines();
        let mut last = None;
        for _ in 0..=down {
            let Some(line) = lines.next() else {
                let end: Option<Line<'_>> = last;
                return end.map_or(Point::default(), |line| Point {
                    row: line.row.start,
                    at: line.row.text.len(),
                });
            };
            last = Some(line);
        }
        last.map_or(Point::default(), |line| Point {
            row: line.row.start,
            at: of(line.laid, line.line, x + self.left),
        })
    }

    /// How many rows are missing around the screen, of `wanted` before it and after it: whether
    /// more of the file is to be read.
    pub fn is_short(&self, wanted: usize) -> bool {
        let (Some(first), Some(last)) = (self.rows.first(), self.rows.last()) else {
            return false;
        };
        let (row, _) = self.top;
        let after = self.rows.len() - row;
        (row < wanted && first.row.start > self.file.start)
            || (after < wanted + self.whole_lines() && last.row.next < self.file.end)
    }

    /// Where the screen is in the file, for its bar: from 0 at the start to 1 at the end; and how
    /// much of the file it shows.
    pub fn bar(&self) -> (f64, f64) {
        let length = float(self.file.end - self.file.start);
        if self.rows.is_empty() || length <= 0.0 {
            return (0.0, 1.0);
        }
        let first = self.first();
        let last = self.away(first, self.whole_lines() - 1, false);
        let from = self.byte(first.0, self.laid(first.0).span(first.1).start);
        let foot = &self.rows[last.0].row;
        let to = match self.laid(last.0).span(last.1).end {
            // With what ends the line.
            end if end == foot.text.len() => float(foot.next - self.file.start),
            end => self.byte(last.0, end),
        };
        let shows = ((to - from) / length).clamp(0.0, 1.0);
        let hidden = length - (to - from);
        let at = if self.has_end() && last == self.end() {
            // The whole of it: no bar has a place in it.
            if from <= 0.0 { 0.0 } else { 1.0 }
        } else {
            (from / hidden.max(1.0)).clamp(0.0, 1.0)
        };
        (at, shows)
    }

    /// The byte of the file, from the start of its text, where the bar is at `at`.
    pub fn byte_of_bar(&self, at: f64) -> u64 {
        let (_, shows) = self.bar();
        let length = float(self.file.end - self.file.start);
        let byte = (at.clamp(0.0, 1.0) * length * (1.0 - shows)).floor();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a place in the file, at least 0"
        )]
        let byte = byte as u64;
        self.file.start + byte
    }

    /// Where byte `at` of the text of row `row` is, from the start of the file's text. Only near,
    /// where the file has another encoding than the text.
    fn byte(&self, row: usize, at: usize) -> f64 {
        let row = &self.rows[row].row;
        let share = float(at) / float(row.text.len().max(1));
        float(row.start - self.file.start) + float(row.next - row.start) * share
    }
}

/// `count` as a number of screens and shares are.
fn float(count: impl TryInto<u64>) -> f64 {
    let count: u64 = count.try_into().unwrap_or(u64::MAX);
    #[expect(
        clippy::cast_precision_loss,
        reason = "a share of a file needs no more"
    )]
    let count = count as f64;
    count
}
