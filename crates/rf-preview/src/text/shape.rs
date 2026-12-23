//! How the bytes of an encoding make characters, as far as cutting a file into rows needs it.

use encoding_rs::{
    BIG5, EUC_JP, EUC_KR, Encoding, GB18030, GBK, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE,
};
use memchr::memchr2_iter;

use crate::shown::hex;

/// The most bytes of a line that make one row: a longer line comes in several.
pub(super) const PIECE: usize = 4096;
/// With this many bytes at hand the row that begins them is told.
pub(super) const ENOUGH: usize = PIECE + 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shape {
    /// No characters: bytes, as many in each row.
    Bytes,
    /// Each byte is a character.
    Single,
    Utf8,
    Utf16 {
        big: bool,
    },
    ShiftJis,
    EucJp,
    /// GB18030, with characters of two and of four bytes.
    Gb,
    /// EUC-KR and Big5: a lead byte and one more.
    Pairs,
}

/// The row that some bytes begin with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Span {
    /// How many bytes are its text.
    pub(super) text: usize,
    /// How many it takes, with what ends its line: where the next row begins.
    pub(super) next: usize,
    /// Whether its line ends with it.
    pub(super) ends: bool,
}

impl Shape {
    pub(super) fn of(encoding: &'static Encoding) -> Shape {
        if encoding == UTF_8 {
            Shape::Utf8
        } else if encoding == UTF_16LE {
            Shape::Utf16 { big: false }
        } else if encoding == UTF_16BE {
            Shape::Utf16 { big: true }
        } else if encoding == SHIFT_JIS {
            Shape::ShiftJis
        } else if encoding == EUC_JP {
            Shape::EucJp
        } else if encoding == GB18030 || encoding == GBK {
            Shape::Gb
        } else if encoding == EUC_KR || encoding == BIG5 {
            Shape::Pairs
        } else {
            Shape::Single
        }
    }

    /// How many bytes the smallest character has.
    pub(super) fn unit(self) -> usize {
        match self {
            Shape::Utf16 { .. } => 2,
            _ => 1,
        }
    }

    /// Whether the bytes around a place tell where a character begins
    /// ([`into_character`](Self::into_character)).
    pub(super) fn is_read_back(self) -> bool {
        matches!(self, Shape::Single | Shape::Utf8 | Shape::Utf16 { .. })
    }

    /// The row `bytes` begin with; `last` when the file ends with them. `None` when more of them
    /// must be read to tell, which [`ENOUGH`] of them never need.
    pub(super) fn row(self, bytes: &[u8], last: bool) -> Option<Span> {
        if self == Shape::Bytes {
            let row = bytes.len().min(hex::WIDE);
            return (row == hex::WIDE || last).then_some(Span {
                text: row,
                next: row,
                ends: true,
            });
        }
        let unit = self.unit();
        let near = &bytes[..bytes.len().min(PIECE + unit)];
        if let Some(text) = self.line_end(near) {
            let mut next = text + unit;
            if self.is(bytes, text, b'\r') {
                if bytes.len() < next + unit && !last {
                    return None;
                }
                if self.is(bytes, next, b'\n') {
                    next += unit;
                }
            }
            return Some(Span {
                text,
                next,
                ends: true,
            });
        }
        if bytes.len() < ENOUGH {
            if !last {
                // The character it would be cut in is not whole.
                return None;
            }
            if bytes.len() < PIECE + unit {
                let all = bytes.len();
                return Some(Span {
                    text: all,
                    next: all,
                    ends: true,
                });
            }
        }
        let cut = self.cut(bytes);
        Some(Span {
            text: cut,
            next: cut,
            ends: false,
        })
    }

    /// Where the first line of `bytes` ends: at a line feed or a carriage return.
    fn line_end(self, bytes: &[u8]) -> Option<usize> {
        let mut ends = memchr2_iter(b'\n', b'\r', bytes);
        let Shape::Utf16 { big } = self else {
            // In no other encoding is a byte below 0x30 a part of a longer character.
            return ends.next();
        };
        ends.find_map(|at| {
            let start = if big { at.checked_sub(1)? } else { at };
            let other = if big { start } else { at + 1 };
            (start % 2 == 0 && bytes.get(other) == Some(&0)).then_some(start)
        })
    }

    /// Whether the character at `at` of `bytes` is `wanted`.
    fn is(self, bytes: &[u8], at: usize, wanted: u8) -> bool {
        match self {
            Shape::Utf16 { big } => {
                let unit = if big { [0, wanted] } else { [wanted, 0] };
                bytes.get(at..at + 2) == Some(&unit)
            }
            _ => bytes.get(at) == Some(&wanted),
        }
    }

    /// The end of the last character that ends within the first [`PIECE`] of `bytes`, which are
    /// more than that and begin with a character.
    fn cut(self, bytes: &[u8]) -> usize {
        match self {
            Shape::Single => PIECE,
            Shape::Utf8 | Shape::Utf16 { .. } => PIECE - self.into_character(bytes, PIECE),
            _ => {
                let mut at = 0;
                loop {
                    let next = at + self.step(&bytes[at..]);
                    if next > PIECE {
                        return at;
                    }
                    at = next;
                }
            }
        }
    }

    /// How many bytes before `at` of `bytes` the character begins that `at` is in the middle of,
    /// as far as the bytes around it tell: 0 when it begins one, and always for the encodings that
    /// can only be read from the start of a line.
    pub(super) fn into_character(self, bytes: &[u8], at: usize) -> usize {
        match self {
            Shape::Utf8 => {
                let begins = |back: &usize| {
                    let byte = at.checked_sub(*back).and_then(|at| bytes.get(at));
                    byte.is_none_or(|byte| byte & 0xC0 != 0x80)
                };
                // Bytes that are no UTF-8 are cut anywhere.
                (0..4).find(begins).unwrap_or(0)
            }
            Shape::Utf16 { big } => {
                let high = |at: usize| bytes.get(if big { at } else { at + 1 }).copied();
                let second = high(at).is_some_and(|byte| (0xDC..=0xDF).contains(&byte));
                let first = at.checked_sub(2).and_then(high);
                if second && first.is_some_and(|byte| (0xD8..=0xDB).contains(&byte)) {
                    2
                } else {
                    0
                }
            }
            _ => 0,
        }
    }

    /// How many bytes the character has that `bytes`, which are not empty, begin with.
    fn step(self, bytes: &[u8]) -> usize {
        let at = |index: usize| bytes.get(index).copied().unwrap_or(0);
        let (lead, second) = (at(0), at(1));
        match self {
            Shape::ShiftJis if matches!(lead, 0x81..=0x9F | 0xE0..=0xFC) && second >= 0x40 => 2,
            Shape::EucJp if lead == 0x8F && second >= 0xA1 && at(2) >= 0xA1 => 3,
            Shape::EucJp if matches!(lead, 0x8E | 0xA1..=0xFE) && second >= 0xA1 => 2,
            Shape::Gb | Shape::Pairs if matches!(lead, 0x81..=0xFE) && second >= 0x40 => 2,
            Shape::Gb
                if matches!((lead, second), (0x81..=0xFE, b'0'..=b'9'))
                    && matches!((at(2), at(3)), (0x81..=0xFE, b'0'..=b'9')) =>
            {
                4
            }
            _ => 1,
        }
    }
}
