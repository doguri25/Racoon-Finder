//! The bytes of what is no text, in rows: where they stand, each of them, and as letters.

use std::ops::Range;

use super::{Line, Span, Tone};

/// From so many bytes in a row there is room for the whole of a place, and a gap in the middle.
pub const WIDE: usize = 16;
/// Where the letters begin in the [`cells`] of a row of [`WIDE`].
pub const LETTERS: usize = column(WIDE);

/// The row of `bytes`, `width` of them at most, which stand at `at` in their file.
pub fn line(at: u64, bytes: &[u8], width: usize) -> Line {
    let place = if width >= WIDE {
        format!("{at:08x}  ")
    } else {
        format!("{at:04x} ")
    };
    let mut row = Row(vec![Span::new(place, Tone::Quiet)]);
    row.fill(bytes, width);
    Line {
        spans: row.0,
        ..Line::default()
    }
}

/// The rows of `bytes`, which their file begins with.
pub fn lines(bytes: &[u8], width: usize) -> Vec<Line> {
    let width = width.max(1);
    let rows = (0u64..).step_by(width).zip(bytes.chunks(width));
    rows.map(|(at, row)| line(at, row, width)).collect()
}

/// A row of `bytes`, [`WIDE`] of them at most, without its place.
pub fn cells(bytes: &[u8]) -> Vec<Span> {
    let mut row = Row(Vec::new());
    row.fill(bytes, WIDE);
    row.0
}

/// Where the digits of the byte `place` stand in the [`cells`] of a row.
pub const fn column(place: usize) -> usize {
    3 * place + place / (WIDE / 2)
}

/// The byte whose digits `column` of the [`cells`] of a row is at, or the one after it; [`WIDE`]
/// in the letters.
pub fn place(column: usize) -> usize {
    (0..WIDE)
        .find(|place| column < self::column(*place) + 2)
        .unwrap_or(WIDE)
}

/// The bytes of a row of `count` that `columns` of its [`cells`] show a part of, by their digits
/// or by their letters.
pub fn within(columns: Range<usize>, count: usize) -> Range<usize> {
    let shows = |place: &usize| {
        let digits = column(*place)..column(*place) + 2;
        let letter = LETTERS + place..LETTERS + place + 1;
        [digits, letter]
            .iter()
            .any(|it| it.start < columns.end && columns.start < it.end)
    };
    let first = (0..count).find(shows).unwrap_or(count);
    let last = (first..count).rev().find(shows);
    first..last.map_or(first, |last| last + 1)
}

/// The bytes that the [`cells`] of a row, whose letters are `text`, stand for.
pub fn bytes(text: &str) -> impl Iterator<Item = u8> {
    let digits = (0..WIDE).map(|place| text.get(column(place)..column(place) + 2));
    digits.map_while(|digits| u8::from_str_radix(digits?, 16).ok())
}

struct Row(Vec<Span>);

impl Row {
    fn fill(&mut self, bytes: &[u8], width: usize) {
        let wide = width >= WIDE;
        for place in 0..width {
            // The halves of a row stand apart.
            let blank = if wide && place > 0 && place % (WIDE / 2) == 0 {
                " "
            } else {
                ""
            };
            match bytes.get(place) {
                Some(0) => self.push(&format!("{blank}00 "), Tone::Quiet),
                Some(byte) => self.push(&format!("{blank}{byte:02x} "), Tone::Plain),
                None => self.push(&format!("{blank}   "), Tone::Plain),
            }
        }
        if wide {
            self.push(" ", Tone::Plain);
        }
        for byte in bytes.iter().take(width) {
            match byte {
                0x20..=0x7e => self.push(&char::from(*byte).to_string(), Tone::Letters),
                _ => self.push(".", Tone::Quiet),
            }
        }
    }

    fn push(&mut self, text: &str, tone: Tone) {
        match self.0.last_mut() {
            Some(last) if last.tone == tone => last.text.push_str(text),
            _ => self.0.push(Span::new(text, tone)),
        }
    }
}
