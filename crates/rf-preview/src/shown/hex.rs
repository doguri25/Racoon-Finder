//! The bytes of what is no text, in rows: where they stand, each of them, and as letters.

use super::{Line, Span, Tone};

/// From so many bytes in a row there is room for the whole of a place, and a gap in the middle.
const WIDE: usize = 16;

/// The row of `bytes`, `width` of them at most, which stand at `at` in their file.
pub fn line(at: u64, bytes: &[u8], width: usize) -> Line {
    let wide = width >= WIDE;
    let place = if wide {
        format!("{at:08x}  ")
    } else {
        format!("{at:04x} ")
    };
    let mut row = Row(vec![Span::new(place, Tone::Quiet)]);
    for place in 0..width {
        // The halves of a row stand apart.
        let blank = if wide && place > 0 && place % 8 == 0 {
            " "
        } else {
            ""
        };
        match bytes.get(place) {
            Some(0) => row.push(&format!("{blank}00 "), Tone::Quiet),
            Some(byte) => row.push(&format!("{blank}{byte:02x} "), Tone::Plain),
            None => row.push(&format!("{blank}   "), Tone::Plain),
        }
    }
    if wide {
        row.push(" ", Tone::Plain);
    }
    for byte in bytes.iter().take(width) {
        match byte {
            0x20..=0x7e => row.push(&char::from(*byte).to_string(), Tone::Letters),
            _ => row.push(".", Tone::Quiet),
        }
    }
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

struct Row(Vec<Span>);

impl Row {
    fn push(&mut self, text: &str, tone: Tone) {
        match self.0.last_mut() {
            Some(last) if last.tone == tone => last.text.push_str(text),
            _ => self.0.push(Span::new(text, tone)),
        }
    }
}
