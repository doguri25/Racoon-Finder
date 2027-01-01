//! The words of a page.
//!
//! A PDF file knows no words and no lines: it puts letters at places, in any order. Here the
//! letters that stand on one line come together, a gap between them becomes a space, and what is
//! drawn twice to look bold counts once. A scan has no letters, unless a program read them and put
//! them, unseen, behind its picture: those count.

use std::cmp::Reverse;
use std::ops::Range;
use std::time::{Duration, Instant};

use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::{BfString, WritingMode};
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, interpret_page,
};
use hayro::hayro_syntax::page::Page;
use hayro::kurbo::{Affine, BezPath, Point, Rect, Vec2};
use rf_search::ContentPattern;
use serde::{Deserialize, Serialize};
use unicode_normalization::char::compose;

use super::PageSize;
use super::outline::{Link, points};
use crate::apart::Bounds;
use crate::drawing::finding_fonts;

/// The most letters of a page that are read.
const MOST_LETTERS: usize = 1_000_000;
/// How far below its line a letter reaches, and how far above, in thousandths of its size.
const BELOW: f64 = -220.0;
const ABOVE: f64 = 880.0;
/// A gap this wide, as a part of the size of the letters, is a space.
const SPACE: f64 = 0.22;
/// A gap this wide ends a line: the next column begins.
const COLUMN: f64 = 1.3;
/// How many lines back a letter is looked for a line: some programs write all letters of one font
/// before those of the next.
const BACK: usize = 400;

/// Where a letter stands, in points from the page's top left corner.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Place {
    fn with(self, other: Place) -> Place {
        Place {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    /// How far (`x`, `y`) is from it, squared. A step across the lines counts for more than one
    /// along them.
    fn far(self, x: f32, y: f32) -> f32 {
        let past = |at: f32, from: f32, to: f32| (from - at).max(at - to).max(0.0);
        let (dx, dy) = (
            past(x, self.left, self.right),
            past(y, self.top, self.bottom),
        );
        dx * dx + 9.0 * dy * dy
    }
}

/// The words of a page. Letters are counted from zero, and each has its place; so has a space, and
/// the end of a line, which has no width.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PageWords {
    letters: Vec<char>,
    places: Vec<Place>,
    /// The first letter of each line, and whether the line runs down the page.
    lines: Vec<(usize, bool)>,
    pub links: Vec<Link>,
    /// How many letters the page shows beside these, whose fonts do not say which they are.
    pub nameless: usize,
    /// What is written beside the page, where nobody sees it.
    pub beyond: String,
    /// The page took too long, or has more letters than are kept.
    pub is_cut: bool,
}

impl PageWords {
    /// How many letters there are.
    pub fn len(&self) -> usize {
        self.letters.len()
    }

    pub fn is_empty(&self) -> bool {
        self.letters.is_empty()
    }

    /// The text of the letters in `range`.
    pub fn text(&self, range: Range<usize>) -> String {
        self.letters.get(range).unwrap_or_default().iter().collect()
    }

    /// Between which letters (`x`, `y`) is: a place from zero to [`len`](Self::len).
    pub fn between(&self, x: f32, y: f32) -> usize {
        let Some(at) = self.nearest(x, y) else {
            return 0;
        };
        let place = self.places[at];
        let past = if self.runs_down(at) {
            y > f32::midpoint(place.top, place.bottom)
        } else {
            x > f32::midpoint(place.left, place.right)
        };
        at + usize::from(past && self.letters[at] != '\n')
    }

    /// The letter that is nearest to (`x`, `y`).
    pub fn nearest(&self, x: f32, y: f32) -> Option<usize> {
        let far = self.places.iter().map(|place| place.far(x, y));
        let nearest = far.enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
        nearest.map(|(at, _)| at)
    }

    fn line_at(&self, at: usize) -> usize {
        let after = self.lines.partition_point(|(first, _)| *first <= at);
        after.saturating_sub(1)
    }

    fn runs_down(&self, at: usize) -> bool {
        self.lines.get(self.line_at(at)).is_some_and(|line| line.1)
    }

    /// The line the letter `at` is in, without its end.
    pub fn line(&self, at: usize) -> Range<usize> {
        let line = self.line_at(at);
        let first = |line: usize| self.lines.get(line).map(|line| line.0);
        let end = first(line + 1).map_or(self.len(), |next| next - 1);
        first(line).unwrap_or(0)..end
    }

    /// The word the letter `at` is in: letters and digits, or signs, or blanks of one line.
    pub fn word(&self, at: usize) -> Range<usize> {
        let kind = |at: usize| {
            let letter = self.letters[at];
            (
                letter.is_alphanumeric() || letter == '_',
                letter.is_whitespace(),
            )
        };
        let line = self.line(at);
        if !line.contains(&at) {
            return at.min(self.len())..at.min(self.len());
        }
        let same = |other: &usize| kind(*other) == kind(at);
        let before = line.clone().take(at - line.start).rev().take_while(same);
        let after = (at..line.end).take_while(same);
        at - before.count()..at + after.count()
    }

    /// What the letters in `range` cover: one place for each line.
    pub fn covered(&self, range: Range<usize>) -> Vec<Place> {
        let mut covered = Vec::new();
        let mut at = range.start;
        let end = range.end.min(self.len());
        while at < end {
            let line = self.line(at);
            let until = end.min(line.end);
            let places = self.places.get(at..until).unwrap_or_default();
            covered.extend(places.iter().copied().reduce(Place::with));
            // Past the end of the line, which covers nothing.
            at = until.max(at) + 1;
        }
        covered
    }

    /// Where `pattern` matches. A line end counts as a space, and as nothing: Korean words are cut
    /// anywhere by one, and an English word at a hyphen.
    pub fn find(&self, pattern: &ContentPattern) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        for joined in [false, true] {
            let mut text = String::with_capacity(self.len());
            // The letter each byte of `text` belongs to.
            let mut from = Vec::with_capacity(self.len());
            let mut cuts = Vec::new();
            for (at, &letter) in self.letters.iter().enumerate() {
                let before = |back: usize| at.checked_sub(back).map(|at| self.letters[at]);
                let after = |on: usize| self.letters.get(at + on).copied();
                let small = |letter: Option<char>| letter.is_some_and(char::is_lowercase);
                let hyphen = matches!(letter, '-' | '\u{ad}' | '\u{2010}')
                    && after(1) == Some('\n')
                    && small(before(1))
                    && small(after(2));
                let letter = match letter {
                    '\n' if joined => {
                        cuts.push(at);
                        continue;
                    }
                    _ if joined && hyphen => continue,
                    '\n' => ' ',
                    letter => letter,
                };
                text.push(letter);
                from.resize(text.len(), at);
            }
            for place in pattern.places_in(&text) {
                let (first, last) = (from[place.start], from[place.end - 1]);
                // Within a line both ways find the same.
                let cut = cuts.partition_point(|&cut| cut < first);
                if !joined || cuts.get(cut).is_some_and(|&cut| cut < last) {
                    found.push(first..last + 1);
                }
            }
        }
        found.sort_by_key(|range| (range.start, Reverse(range.end)));
        // One that lies in another is the same find, cut by the line end.
        let mut end = 0;
        found.retain(|range| {
            let new = range.end > end;
            end = end.max(range.end);
            new
        });
        found
    }
}

/// A letter, or a few that are one sign (`ﬁ`), as the page puts it.
struct Mark {
    text: BfString,
    place: Place,
    /// Where it begins and ends along its line, and how far across the page the line is.
    begin: f64,
    end: f64,
    across: f64,
    /// Its height.
    size: f64,
}

impl Mark {
    /// Whether `other`, which stands next to it, is the same letter: drawn twice, to look bold.
    fn is_twice(&self, other: &Mark) -> bool {
        let step = (other.begin - self.begin).abs();
        other.text == self.text && step < 0.15 * self.size
    }
}

/// Letters of one line, by their order along it.
struct Line {
    /// The way it runs.
    along: Vec2,
    marks: Vec<Mark>,
    down: bool,
    /// Where its first letter begins.
    begin: f64,
    last: Last,
}

/// Where the last letter of a line is.
#[derive(Clone, Copy)]
struct Last {
    begin: f64,
    end: f64,
    across: f64,
    size: f64,
}

impl Last {
    fn of(mark: &Mark) -> Last {
        Last {
            begin: mark.begin,
            end: mark.end,
            across: mark.across,
            size: mark.size,
        }
    }

    fn or(self, other: Last) -> Last {
        if other.begin >= self.begin {
            other
        } else {
            self
        }
    }
}

impl Line {
    fn new(along: Vec2, down: bool, mark: Mark) -> Line {
        Line {
            along,
            down,
            begin: mark.begin,
            last: Last::of(&mark),
            marks: vec![mark],
        }
    }

    /// How far letters from `begin` to `end` are from it, when they stand on it and no column lies
    /// between.
    fn gap(&self, begin: f64, end: f64, across: f64, size: f64) -> Option<f64> {
        let last = self.last;
        let size = last.size.max(size);
        // A note above or below the line belongs to it.
        if (last.across - across).abs() > 0.4 * size {
            return None;
        }
        let gap = (begin - last.end).max(self.begin - end).max(0.0);
        (gap <= COLUMN * size).then_some(gap)
    }

    /// Puts `mark` where it stands, unless it is there already.
    fn take(&mut self, mark: Mark) {
        let at = self
            .marks
            .partition_point(|other| other.begin <= mark.begin);
        let twice = |other: Option<&Mark>| other.is_some_and(|other| mark.is_twice(other));
        let before = at.checked_sub(1).and_then(|before| self.marks.get(before));
        if !twice(before) && !twice(self.marks.get(at)) {
            self.begin = self.begin.min(mark.begin);
            self.last = self.last.or(Last::of(&mark));
            self.marks.insert(at, mark);
        }
    }

    /// Takes the letters of `other`, which are not in their order then.
    fn join(&mut self, other: Line) {
        self.begin = self.begin.min(other.begin);
        self.last = self.last.or(other.last);
        self.marks.extend(other.marks);
    }

    /// Puts its letters in their order, each once.
    fn sort(&mut self) {
        self.marks.sort_by(|a, b| a.begin.total_cmp(&b.begin));
        self.marks.dedup_by(|mark, before| mark.is_twice(before));
    }
}

/// Lines that letters written later have closed the gap between are one.
fn joined(lines: Vec<Line>) -> Vec<Line> {
    let mut joined: Vec<Line> = Vec::with_capacity(lines.len());
    for line in lines {
        let (begin, end) = (line.begin, line.last.end);
        let across = line.marks.first().map_or(0.0, |mark| mark.across);
        let size = line.marks.first().map_or(0.0, |mark| mark.size);
        let same = joined.iter_mut().rev().take(BACK).find(|other| {
            let way = other.down == line.down && other.along.dot(line.along) > 0.999;
            way && other.gap(begin, end, across, size).is_some()
        });
        match same {
            Some(same) => same.join(line),
            None => joined.push(line),
        }
    }
    joined.iter_mut().for_each(Line::sort);
    joined
}

/// Reads the words of `page`, which `upright` turns the right way up and makes as large as `size`.
pub fn read(
    page: &Page<'_>,
    upright: Affine,
    size: PageSize,
    settings: &InterpreterSettings,
) -> PageWords {
    let cache = InterpreterCache::new();
    let shown = Rect::new(0.0, 0.0, f64::from(size.width), f64::from(size.height));
    let mut context = Context::new(upright, shown, &cache, page.xref(), settings.clone());
    let mut reader = Reader {
        on_page: Lines::default(),
        beyond: Lines::default(),
        shown,
        letters: 0,
        nameless: 0,
        is_cut: false,
        begun: Instant::now(),
        fonts: finding_fonts(),
    };
    interpret_page(page, &mut context, &mut reader);
    let beyond = written(joined(reader.beyond.lines));
    PageWords {
        nameless: reader.nameless,
        beyond: beyond.text(0..beyond.len()),
        is_cut: reader.is_cut,
        ..written(joined(reader.on_page.lines))
    }
}

/// The lines that letters have been put into so far.
#[derive(Default)]
struct Lines {
    lines: Vec<Line>,
    /// The line the last letter went to.
    last: usize,
}

/// A device that draws nothing and keeps the letters.
struct Reader {
    on_page: Lines,
    beyond: Lines,
    shown: Rect,
    letters: usize,
    nameless: usize,
    is_cut: bool,
    begun: Instant,
    /// How long the fonts of the system took to find before that.
    fonts: Duration,
}

impl Reader {
    /// It took too long, beside finding the fonts of the system.
    fn is_late(&self) -> bool {
        let fonts = finding_fonts().saturating_sub(self.fonts);
        self.begun.elapsed().saturating_sub(fonts) > Bounds::PAGES.latest / 2
    }

    fn letter(&mut self, glyph: &Glyph<'_>, at: Affine, down: bool) {
        let advance = match glyph {
            Glyph::Outline(glyph) => glyph.advance_width(),
            Glyph::Type3(glyph) => glyph.advance_width(),
        };
        let wide = f64::from(advance.unwrap_or(500.0)).clamp(0.0, 4000.0);
        let corners = [(0.0, BELOW), (0.0, ABOVE), (wide, BELOW), (wide, ABOVE)];
        let corners = corners.map(|(x, y)| at * Point::new(x, y));
        let Some(place) = bounds(&corners) else {
            return;
        };
        let is_on_page = self.shown.inflate(1.0, 1.0).contains(place.center());
        let Some(text) = glyph.as_unicode() else {
            self.nameless += usize::from(is_on_page);
            return;
        };
        let up = (corners[1] - corners[0]).hypot() / (ABOVE - BELOW) * 1000.0;
        let (from, to, side) = if down {
            // From the middle of its head to that of its foot.
            let middle = wide / 2.0;
            (
                at * Point::new(middle, ABOVE),
                at * Point::new(middle, ABOVE - 1000.0),
                up,
            )
        } else {
            (at * Point::ORIGIN, at * Point::new(wide.max(1.0), 0.0), up)
        };
        let along = to - from;
        let length = along.hypot();
        if !(length > 1e-6 && side > 1e-3) {
            return;
        }
        let along = along / length;
        let far = |point: Point| point.to_vec2().dot(along);
        self.letters += 1;
        let lines = if is_on_page {
            &mut self.on_page
        } else {
            &mut self.beyond
        };
        lines.put(
            along,
            down,
            Mark {
                text,
                place: Place {
                    left: points(place.x0),
                    top: points(place.y0),
                    right: points(place.x1),
                    bottom: points(place.y1),
                },
                begin: far(from),
                end: far(to),
                across: from.to_vec2().cross(along),
                size: side,
            },
        );
    }
}

impl Lines {
    /// Puts `mark` into the line it stands on, the nearest when there are two, or begins one.
    fn put(&mut self, along: Vec2, down: bool, mark: Mark) {
        let gap = |line: &Line| {
            let same = line.down == down && line.along.dot(along) > 0.999;
            same.then(|| line.gap(mark.begin, mark.end, mark.across, mark.size))
                .flatten()
        };
        // Mostly the last letter's.
        let last = self.lines.get(self.last);
        let next = last.and_then(gap).is_some_and(|gap| gap < 0.5 * mark.size);
        if !next {
            let lines = self.lines.iter().enumerate().rev().take(BACK);
            let gaps = lines.filter_map(|(at, line)| Some((at, gap(line)?)));
            let nearest = gaps.min_by(|a, b| a.1.total_cmp(&b.1));
            self.last = nearest.map_or(self.lines.len(), |(at, _)| at);
        }
        if let Some(line) = self.lines.get_mut(self.last) {
            line.take(mark);
        } else {
            self.lines.push(Line::new(along, down, mark));
        }
    }
}

fn bounds(corners: &[Point; 4]) -> Option<Rect> {
    let first = Rect::from_points(corners[0], corners[3]);
    let all = corners
        .iter()
        .fold(first, |all, &corner| all.union_pt(corner));
    all.is_finite().then_some(all)
}

impl<'a> Device<'a> for Reader {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}

    fn push_clip_path(&mut self, _: &ClipPath) {}

    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        // What was read by then is better than nothing.
        if self.is_late() || self.letters > MOST_LETTERS {
            self.is_cut = true;
            return;
        }
        let down = run.writing_mode() == WritingMode::Vertical;
        for glyph in run.glyphs() {
            self.letter(glyph, props.transform * glyph.transform(), down);
        }
    }

    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}

    fn pop_clip(&mut self) {}

    fn pop_transparency_group(&mut self) {}
}

/// The words the `lines` make.
fn written(lines: Vec<Line>) -> PageWords {
    let mut words = PageWords::default();
    for line in lines {
        let spread = is_spread(&line);
        let start = words.len();
        let mut before: Option<&Mark> = None;
        for mark in &line.marks {
            if let Some(before) = before {
                let gap = mark.begin - before.end;
                let blank = words
                    .letters
                    .last()
                    .is_some_and(|last| last.is_whitespace());
                if gap > SPACE * before.size.max(mark.size) && !spread && !blank {
                    let between = Place {
                        left: before.place.right.min(mark.place.right),
                        right: mark.place.left.max(before.place.left),
                        ..before.place.with(mark.place)
                    };
                    words.put(' ', between, start);
                }
            }
            match &mark.text {
                BfString::Char(letter) => words.letters_of(*letter, mark.place, start),
                BfString::String(text) => words.few(text, mark.place, start),
            }
            before = Some(mark);
        }
        while words.len() > start && words.letters.last().is_some_and(|last| *last == ' ') {
            words.letters.pop();
            words.places.pop();
        }
        if words.len() > start {
            words.lines.push((start, line.down));
            let last = words.places[words.len() - 1];
            words.letters.push('\n');
            words.places.push(Place {
                left: last.right,
                ..last
            });
        }
    }
    // The last line has no end of its own.
    words.letters.pop();
    words.places.pop();
    words
}

/// Whether the letters of `line` stand apart as a heading's do, which makes no words of them.
fn is_spread(line: &Line) -> bool {
    let blank = |mark: &Mark| match &mark.text {
        BfString::Char(letter) => letter.is_whitespace(),
        BfString::String(text) => text.trim().is_empty(),
    };
    if line.marks.len() < 3 || line.marks.iter().any(blank) {
        return false;
    }
    let gaps = line.marks.windows(2);
    let gaps = gaps.map(|pair| (pair[1].begin - pair[0].end) / pair[0].size.max(pair[1].size));
    let (least, most) = gaps.fold((f64::MAX, 0.0_f64), |(least, most), gap| {
        (least.min(gap), most.max(gap))
    });
    least > SPACE && most < least * 1.5
}

impl PageWords {
    /// Puts `letter` after the others of the line that begins at `start`, as one with the last when
    /// the two make one: Hangul in its parts, or a letter and its accent.
    fn put(&mut self, letter: char, place: Place, start: usize) {
        if self.len() > start
            && let (Some(last), Some(at)) = (self.letters.last_mut(), self.places.last_mut())
            && let Some(one) = compose(*last, letter)
        {
            *last = one;
            *at = at.with(place);
            return;
        }
        self.letters.push(letter);
        self.places.push(place);
    }

    fn letters_of(&mut self, letter: char, place: Place, start: usize) {
        match letter {
            '\u{fb00}' => self.few("ff", place, start),
            '\u{fb01}' => self.few("fi", place, start),
            '\u{fb02}' => self.few("fl", place, start),
            '\u{fb03}' => self.few("ffi", place, start),
            '\u{fb04}' => self.few("ffl", place, start),
            '\u{fb05}' | '\u{fb06}' => self.few("st", place, start),
            _ if letter.is_control() || letter == '\u{feff}' => {}
            _ if letter.is_whitespace() => self.put(' ', place, start),
            _ => self.put(letter, place, start),
        }
    }

    /// Several letters in one `place`, each with its part of it.
    fn few(&mut self, text: &str, place: Place, start: usize) {
        let count = u16::try_from(text.chars().count()).unwrap_or(u16::MAX);
        let wide = (place.right - place.left) / f32::from(count.max(1));
        for (at, letter) in (0..count).zip(text.chars()) {
            let left = place.left + wide * f32::from(at);
            let part = Place {
                left,
                right: left + wide,
                ..place
            };
            if !letter.is_control() {
                self.put(letter, part, start);
            }
        }
    }
}
