//! How a row of a text file lies on the screen of the text viewer (VIEW-06): where it breaks when
//! it is wrapped, what of it shows, and which of its characters is at a point.
//!
//! Slint draws a text and tells how wide it is, but not where its lines break or its characters
//! are. So the viewer breaks a row itself, by the widths of its characters ([`Widths`]): each line
//! of the screen is a text of its own, all of them are as high, and a found word or a selection has
//! its place.
//!
//! What a character is here is what a person takes for one: a letter with its accents, a Korean
//! syllable written in parts, an emoji of several.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;

use rf_preview::shown::Tone;
use rf_preview::text::Row;
use unicode_segmentation::UnicodeSegmentation as _;

/// How many spaces a tab goes on to a multiple of.
const TAB: f32 = 4.0;
/// How many of a character are measured side by side: the width of one alone may be rounded.
const SIDE_BY_SIDE: usize = 16;
/// The characters whose widths are kept.
const KEPT: usize = 20_000;

/// Tells how wide a text is in the font of the viewer at a size of one, on one line.
pub type Measure = Box<dyn Fn(&str) -> f32>;

/// How wide each character is in the font of the viewer, at a size of one: measured once.
pub struct Widths {
    measure: Measure,
    known: RefCell<HashMap<Box<str>, f32>>,
}

impl Widths {
    pub fn new(measure: Measure) -> Widths {
        Widths {
            measure,
            known: RefCell::default(),
        }
    }

    fn of(&self, character: &str) -> f32 {
        let mut known = self.known.borrow_mut();
        if let Some(width) = known.get(character) {
            return *width;
        }
        let several = character.repeat(SIDE_BY_SIDE);
        let width = (self.measure)(&several) / 16.0;
        // What a font has nothing for may have no width: it takes none here either.
        let width = if width.is_finite() {
            width.max(0.0)
        } else {
            0.0
        };
        if known.len() >= KEPT {
            known.clear();
        }
        known.insert(character.into(), width);
        width
    }
}

impl std::fmt::Debug for Widths {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Widths").finish_non_exhaustive()
    }
}

/// What shows for a character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Itself,
    /// A tab: as many spaces.
    Spaces(u8),
    /// The picture of a control character.
    Picture(char),
}

impl Shown {
    /// What shows for `character`, `x` spaces from where its line begins.
    fn of(character: &str, x: f32) -> Shown {
        let mut chars = character.chars();
        match (chars.next(), chars.next()) {
            (Some('\t'), None) => {
                let past = (x + 0.01) % TAB;
                let spaces = [1, 2, 3]
                    .into_iter()
                    .find(|n| past + f32::from(*n) > TAB - 0.5);
                Shown::Spaces(spaces.unwrap_or(4))
            }
            (Some(c @ '\0'..='\u{1f}'), None) => {
                let picture = char::from_u32(0x2400 + u32::from(c));
                Shown::Picture(picture.unwrap_or(char::REPLACEMENT_CHARACTER))
            }
            (Some('\u{7f}'), None) => Shown::Picture('\u{2421}'),
            // These would break the line, which only the file does here.
            (Some('\u{85}' | '\u{2028}' | '\u{2029}'), None) => Shown::Picture('\u{2424}'),
            _ => Shown::Itself,
        }
    }
}

/// A character of a row.
#[derive(Clone, Copy, Debug)]
struct Cell {
    /// Where it begins in the text of the row, in bytes.
    at: usize,
    /// How far from the beginning of its line it begins, and how wide it is.
    x: f32,
    width: f32,
    shown: Shown,
}

/// A row as it lies on the screen: its characters, and the lines they are on.
#[derive(Clone, Debug)]
pub struct Laid {
    cells: Vec<Cell>,
    /// The characters of each line; one empty line for an empty row.
    lines: Vec<Range<usize>>,
    /// How long the text of the row is, in bytes.
    length: usize,
}

/// What of a line shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub text: String,
    /// What the parts of its text mean, each up to a byte of it; nothing where that is not told.
    pub tones: Vec<(usize, Tone)>,
    /// Where it begins, from the left edge of the text: before it, when some of the first
    /// character is out of sight.
    pub x: f32,
}

impl Piece {
    /// What was added to its text last means `tone`.
    fn means(&mut self, tone: Tone) {
        let end = self.text.len();
        match self.tones.last_mut() {
            Some(last) if last.1 == tone => last.0 = end,
            _ => self.tones.push((end, tone)),
        }
    }
}

impl Laid {
    /// Lays `text` out with characters of `size`, in lines of `room` at most; in one line without
    /// it.
    pub fn new(text: &str, widths: &Widths, size: f32, room: Option<f32>) -> Laid {
        let space = (widths.of(" ") * size).max(0.01);
        let mut cells: Vec<Cell> = Vec::new();
        let mut lines = Vec::new();
        // The line that is being filled: where it begins and ends, and where it can break.
        let (mut first, mut x, mut fold) = (0, 0.0, None);
        let (mut before, mut opens) = (Kind::Other, false);
        for (at, character) in text.grapheme_indices(true) {
            let index = cells.len();
            let kind = Kind::of(character);
            let beside = before == Kind::Wide || kind == Kind::Wide;
            let folds = before == Kind::Space || (beside && !opens && !closes(character));
            if index > first && folds {
                fold = Some(index);
            }
            (before, opens) = (kind, is_opening(character));
            let shown = Shown::of(character, x / space);
            let mut picture = [0; 4];
            let width = match shown {
                Shown::Itself => widths.of(character) * size,
                Shown::Spaces(count) => f32::from(count) * space,
                Shown::Picture(c) => widths.of(c.encode_utf8(&mut picture)) * size,
            };
            // Spaces at the end of a line hang over its edge.
            while kind != Kind::Space && index > first && room.is_some_and(|room| x + width > room)
            {
                let next = fold.take().unwrap_or(index);
                lines.push(first..next);
                first = next;
                x = 0.0;
                for cell in &mut cells[next..] {
                    cell.x = x;
                    x += cell.width;
                }
            }
            cells.push(Cell {
                at,
                x,
                width,
                shown,
            });
            x += width;
        }
        lines.push(first..cells.len());
        Laid {
            cells,
            lines,
            length: text.len(),
        }
    }

    /// How many lines it takes.
    pub fn count(&self) -> usize {
        self.lines.len()
    }

    /// The bytes of the row's text on line `line`.
    pub fn span(&self, line: usize) -> Range<usize> {
        let cells = &self.lines[line];
        self.byte(cells.start)..self.byte(cells.end)
    }

    fn byte(&self, cell: usize) -> usize {
        self.cells.get(cell).map_or(self.length, |cell| cell.at)
    }

    /// The line with the character at byte `at`.
    pub fn line_of(&self, at: usize) -> usize {
        let after = self
            .lines
            .partition_point(|cells| self.byte(cells.start) <= at);
        after.saturating_sub(1)
    }

    /// How far from the beginning of `line` the character at byte `at` begins.
    pub fn x_of(&self, line: usize, at: usize) -> f32 {
        let cells = &self.cells[self.lines[line].clone()];
        let before = cells.partition_point(|cell| cell.at < at);
        let next = cells.get(before);
        next.map_or_else(|| self.width(line), |cell| cell.x)
    }

    /// The place between two characters of `line` that is nearest to `x`: where the second begins,
    /// or the end of the line.
    pub fn at_of(&self, line: usize, x: f32) -> usize {
        self.at_from(line, x, 0.5)
    }

    /// Where the character of `line` begins that `x` is on; the last one, past the end.
    pub fn character_at(&self, line: usize, x: f32) -> usize {
        let at = self.at_from(line, x, 1.0);
        let cells = self.lines[line].clone();
        let last = cells.end.checked_sub(1).filter(|last| cells.contains(last));
        last.map_or(at, |last| at.min(self.cells[last].at))
    }

    /// Where the first character of `line` begins that has more than `share` of it right of `x`.
    fn at_from(&self, line: usize, x: f32, share: f32) -> usize {
        let cells = self.lines[line].clone();
        let before = self.cells[cells.clone()].partition_point(|cell| {
            let past = cell.x + cell.width * share;
            past <= x
        });
        self.byte(cells.start + before)
    }

    /// How long `line` is.
    pub fn width(&self, line: usize) -> f32 {
        let last = self.cells[self.lines[line].clone()].last();
        last.map_or(0.0, |cell| cell.x + cell.width)
    }

    /// What of `line`, whose row is `row`, shows in a room `room` wide that begins `left` from the
    /// beginning of the line.
    pub fn piece(&self, row: &Row, line: usize, left: f32, room: f32) -> Piece {
        let cells = self.lines[line].clone();
        let hidden = self.cells[cells.clone()].partition_point(|cell| cell.x + cell.width <= left);
        let first = cells.start + hidden;
        let mut piece = Piece {
            text: String::new(),
            tones: Vec::new(),
            x: 0.0,
        };
        let mut tones = row.tones.iter().peekable();
        for index in first..cells.end {
            let cell = self.cells[index];
            if cell.x - left >= room {
                break;
            }
            if index == first {
                piece.x = cell.x - left;
            }
            match cell.shown {
                Shown::Itself => piece
                    .text
                    .push_str(&row.text[cell.at..self.byte(index + 1)]),
                Shown::Spaces(count) => piece.text.extend((0..count).map(|_| ' ')),
                Shown::Picture(c) => piece.text.push(c),
            }
            while tones.next_if(|(end, _)| *end <= cell.at).is_some() {}
            if let Some((_, tone)) = tones.peek() {
                piece.means(*tone);
            }
        }
        piece
    }
}

/// Whether `character` belongs to what is before it: no line begins with it, unless after a space.
fn closes(character: &str) -> bool {
    let marks = ".,!?:;)]}%\u{2019}\u{201d}\u{2026}\u{3001}\u{3002}\u{3009}\u{300b}\u{300d}\
                 \u{300f}\u{3011}\u{3015}\u{ff01}\u{ff05}\u{ff09}\u{ff0c}\u{ff0e}\u{ff1a}\u{ff1b}\
                 \u{ff1f}\u{ff3d}\u{ff5d}\u{ff63}\u{3005}\u{30fc}";
    character.chars().next().is_some_and(|c| marks.contains(c))
}

/// Whether `character` belongs to what is after it: no line ends with it.
fn is_opening(character: &str) -> bool {
    let marks = "([{\u{2018}\u{201c}\u{3008}\u{300a}\u{300c}\u{300e}\u{3010}\u{3014}\u{ff08}\
                 \u{ff3b}\u{ff5b}\u{ff62}";
    character.chars().next().is_some_and(|c| marks.contains(c))
}

/// Where a line can break beside a character.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// After it.
    Space,
    /// Before it and after it: the letters of Korean, Chinese and Japanese.
    Wide,
    Other,
}

impl Kind {
    fn of(character: &str) -> Kind {
        match character.chars().next() {
            Some(' ' | '\t') => Kind::Space,
            Some(
                '\u{1100}'..='\u{11ff}'
                | '\u{2e80}'..='\u{a4cf}'
                | '\u{ac00}'..='\u{d7a3}'
                | '\u{f900}'..='\u{faff}'
                | '\u{fe30}'..='\u{fe6f}'
                | '\u{ff00}'..='\u{ffef}'
                | '\u{1f300}'..='\u{1faff}'
                | '\u{20000}'..='\u{3ffff}',
            ) => Kind::Wide,
            _ => Kind::Other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font whose letters are half as wide as they are high, and Korean ones as wide.
    pub fn widths() -> Widths {
        Widths::new(Box::new(|text| {
            let each = text
                .graphemes(true)
                .map(|character| match Kind::of(character) {
                    Kind::Wide => 1.0,
                    _ => 0.5,
                });
            each.sum()
        }))
    }

    fn row(text: &str) -> Row {
        Row {
            start: 0,
            next: 0,
            line: None,
            first: true,
            text: text.to_owned(),
            tones: Vec::new(),
        }
    }

    /// The parts of a line mean what those of its row do, also where tabs and pictures stand, and
    /// where the line begins and ends within one.
    #[test]
    fn a_piece_has_the_tones_of_its_row() {
        let mut own = row("if\tx /* \u{1b}가나 */");
        let (word, name) = (2, 4);
        own.tones = vec![
            (word, Tone::Keyword),
            (name, Tone::Plain),
            (own.text.len(), Tone::Comment),
        ];
        let laid = Laid::new(&own.text, &widths(), 20.0, None);
        let parts = |piece: &Piece| {
            let mut from = 0;
            let part = |(end, tone): &(usize, Tone)| {
                let part = piece.text[from..*end].to_owned();
                from = *end;
                (part, *tone)
            };
            piece.tones.iter().map(part).collect::<Vec<_>>()
        };
        let of = |text: &str, tone| (text.to_owned(), tone);
        assert_eq!(
            parts(&laid.piece(&own, 0, 0.0, 1000.0)),
            [
                of("if", Tone::Keyword),
                of("  x", Tone::Plain),
                of(" /* \u{241b}가나 */", Tone::Comment),
            ]
        );
        // Letters of 10: from the second one on, seven of them.
        assert_eq!(
            parts(&laid.piece(&own, 0, 10.0, 60.0)),
            [
                of("f", Tone::Keyword),
                of("  x", Tone::Plain),
                of(" /", Tone::Comment),
            ]
        );
        let plain = Laid::new("if", &widths(), 20.0, None);
        assert_eq!(plain.piece(&row("if"), 0, 0.0, 1000.0).tones, []);
    }

    /// The lines of `text` with letters of 10 by 20.
    fn lines(text: &str, room: f32) -> Vec<String> {
        let laid = Laid::new(text, &widths(), 20.0, Some(room));
        let line = |line| text[laid.span(line)].to_owned();
        (0..laid.count()).map(line).collect()
    }

    #[test]
    fn a_row_breaks_between_words_and_korean_letters() {
        assert_eq!(lines("", 100.0), [""]);
        assert_eq!(lines("0123456789", 100.0), ["0123456789"]);
        assert_eq!(lines("one two three", 100.0), ["one two ", "three"]);
        // The space that does not fit hangs over the edge.
        assert_eq!(
            lines("one  three   four", 80.0),
            ["one  ", "three   ", "four"]
        );
        assert_eq!(lines("가나다라마바사", 100.0), ["가나다라마", "바사"]);
        assert_eq!(lines("ab가나다라마", 100.0), ["ab가나다라", "마"]);
        // A word longer than a line is cut where the line is full.
        assert_eq!(
            lines("no 0123456789012", 100.0),
            ["no ", "0123456789", "012"]
        );
        // Narrower than a letter: one on each line, and it ends.
        assert_eq!(lines("가나", 5.0), ["가", "나"]);
        // What closes stays with what is before it, and what opens with what follows.
        assert_eq!(lines("가나다라마.", 100.0), ["가나다라", "마."]);
        assert_eq!(lines("가나다라「마」", 100.0), ["가나다라", "「마」"]);
        assert_eq!(lines("가나다라 (마", 100.0), ["가나다라 ", "(마"]);
        // Letters of several characters stay whole.
        let parts = "\u{1112}\u{1161}\u{11ab}".repeat(6);
        assert_eq!(lines(&parts, 100.0)[0].chars().count(), 15);
    }

    #[test]
    fn tabs_go_on_to_the_next_stop_and_controls_have_pictures() {
        let text = "a\tb\t\u{1b}[0m";
        let laid = Laid::new(text, &widths(), 20.0, None);
        assert_eq!(laid.count(), 1);
        let all = laid.piece(&row(text), 0, 0.0, 1000.0);
        assert_eq!(all.text, "a   b   \u{241b}[0m");
        assert!((laid.width(0) - 120.0).abs() < 0.1);
        // The second tab begins at 50 and ends at 80.
        assert!((laid.x_of(0, 3) - 50.0).abs() < 0.1 && (laid.x_of(0, 4) - 80.0).abs() < 0.1);
        // Other systems' line ends, which Slint would break the line at.
        let ends = "a\u{85}b\u{2028}c\u{2029}";
        let laid = Laid::new(ends, &widths(), 20.0, None);
        assert_eq!(
            laid.piece(&row(ends), 0, 0.0, 1000.0).text,
            "a\u{2424}b\u{2424}c\u{2424}"
        );
        let four = "abcd\te";
        let laid = Laid::new(four, &widths(), 20.0, None);
        assert_eq!(laid.piece(&row(four), 0, 0.0, 1000.0).text, "abcd    e");
    }

    #[test]
    fn a_point_has_a_character_and_a_character_a_place() {
        let text = "ab가나다라마";
        let laid = Laid::new(text, &widths(), 20.0, Some(100.0));
        for (line, x, at) in [
            (0, -5.0, 0),
            (0, 4.0, 0),
            (0, 6.0, 1),
            (0, 25.0, 2),
            (0, 31.0, 5),
            // Past the end of a line that goes on: where the next one begins.
            (0, 500.0, 14),
            (1, 0.0, 14),
            (1, 500.0, 17),
        ] {
            assert_eq!(laid.at_of(line, x), at, "{line} {x}");
        }
        let characters = [(0, -5.0), (0, 9.0), (0, 500.0), (1, 0.0), (1, 500.0)];
        let characters = characters.map(|(line, x)| laid.character_at(line, x));
        assert_eq!(characters, [0, 0, 11, 14, 14]);
        assert_eq!(
            [0, 5, 13, 14, 17].map(|at| laid.line_of(at)),
            [0, 0, 0, 1, 1]
        );
        assert!((laid.x_of(0, 5) - 40.0).abs() < 0.1);
        assert!(laid.x_of(1, 14).abs() < 0.1 && (laid.x_of(1, 17) - 20.0).abs() < 0.1);
        let empty = Laid::new("", &widths(), 20.0, Some(100.0));
        assert_eq!((empty.at_of(0, 50.0), empty.character_at(0, 50.0)), (0, 0));
    }

    #[test]
    fn only_what_is_in_the_room_shows() {
        let text = "0123456789".repeat(400);
        let laid = Laid::new(&text, &widths(), 20.0, None);
        let piece = laid.piece(&row(&text), 0, 25.0, 40.0);
        assert_eq!(piece.text, "23456");
        assert!((piece.x + 5.0).abs() < 0.1);
        assert_eq!(laid.piece(&row(&text), 0, 1e6, 40.0).text, "");
    }

    #[test]
    fn each_character_is_measured_once() {
        let asked = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = asked.clone();
        let widths = Widths::new(Box::new(move |text| {
            count.set(count.get() + 1);
            assert_eq!(text.chars().count(), SIDE_BY_SIDE);
            f32::NAN
        }));
        for _ in 0..3 {
            Laid::new("aabb ", &widths, 20.0, Some(50.0));
        }
        assert_eq!(asked.get(), 3);
    }
}
