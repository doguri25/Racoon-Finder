//! JPEG XL: its size stands in the first bits of the picture, which is a file of its own or is kept
//! in boxes beside what a camera wrote.

use std::io::{Read, Seek};

use brotli_decompressor::Decompressor;
use rf_core::Moment;

use crate::bounded::{Bounded, big};
use crate::boxes::Boxes;
use crate::facts;
use crate::tags::Tags;

use super::heads::{Head, LARGEST_BLOCK};

/// How the picture begins, and how the boxes do.
const PICTURE: &[u8] = b"\xff\x0a";
const BOXES: &[u8] = b"\0\0\0\x0cJXL \r\n\x87\n";

/// Whether a file that begins with `first` is one.
pub(super) fn is_one(first: &[u8]) -> bool {
    first.starts_with(PICTURE) || first.starts_with(BOXES)
}

/// Bits, of which the lowest of a byte comes first.
struct Bits<'a> {
    from: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    /// The number in the next `count` bits.
    fn next(&mut self, count: u32) -> Option<u32> {
        let mut number = 0;
        for place in 0..count {
            let byte = u32::from(*self.from.get(self.at / 8)?);
            number |= ((byte >> (self.at % 8)) & 1) << place;
            self.at += 1;
        }
        Some(number)
    }

    fn says(&mut self) -> Option<bool> {
        Some(self.next(1)? == 1)
    }

    /// A side of the picture: a `short` one is a multiple of eight.
    fn side(&mut self, short: bool) -> Option<u32> {
        if short {
            return Some((self.next(5)? + 1) * 8);
        }
        let count = match self.next(2)? {
            0 => 9,
            1 => 13,
            2 => 18,
            _ => 30,
        };
        Some(self.next(count)? + 1)
    }
}

/// The width of a picture so high whose sides are to one another as `shape` says.
fn width(height: u32, shape: u32) -> Option<u32> {
    let (wide, high) = match shape {
        1 => (1, 1),
        2 => (12, 10),
        3 => (4, 3),
        4 => (3, 2),
        5 => (16, 9),
        6 => (5, 4),
        _ => (2, 1),
    };
    u32::try_from(u64::from(height) * wide / high).ok()
}

/// When the photo was taken, as `block` says: what a camera wrote after the place where that
/// begins, which some programs leave out.
fn when(block: &[u8]) -> Option<Moment> {
    let tags = if let Some(tags) = Tags::of(block) {
        tags
    } else {
        let begin = usize::try_from(big(block, 0)?).ok()?.checked_add(4)?;
        Tags::of(block.get(begin..)?)?
    };
    facts::when(tags)
}

/// What `packed` holds, or the first of it.
fn unpacked(packed: &[u8]) -> Option<Vec<u8>> {
    /// What the lowest seven bits of the first byte are when so much memory may be needed to unpack
    /// the rest as only programs of their own agree on: a gigabyte.
    const LARGE: u8 = 0x11;
    if packed.first()? & 0x7f == LARGE {
        return None;
    }
    let mut block = Vec::new();
    // What came before the end of a damaged one may be enough.
    let _ = Decompressor::new(packed, 4096)
        .take(LARGEST_BLOCK)
        .read_to_end(&mut block);
    Some(block)
}

impl Head {
    pub(super) fn jxl<R: Read + Seek>(
        &mut self,
        from: &mut Bounded<'_, R>,
        first: &[u8],
    ) -> Option<()> {
        if first.starts_with(PICTURE) {
            return self.jxl_picture(first);
        }
        let mut boxes = Boxes::new(from);
        let whole = boxes.whole();
        boxes.each(whole, |boxes, part| {
            match &part.kind {
                // All of the picture, or its first part after the number of that.
                b"jxlc" | b"jxlp" if self.size.is_none() => {
                    let number = if &part.kind == b"jxlp" { 4 } else { 0 };
                    let begin = part.after(number).and_then(|part| boxes.first_of(part, 64));
                    self.jxl_picture(&begin.unwrap_or_default());
                }
                // How it is turned stands in the picture, and does not count here.
                b"Exif" => {
                    let block = boxes.first_of(part, LARGEST_BLOCK);
                    self.taken = block.and_then(|block| when(&block));
                }
                // The same or another box, packed: what it is comes first.
                b"brob" => {
                    let block = boxes.first_of(part, LARGEST_BLOCK).unwrap_or_default();
                    if let Some(packed) = block.strip_prefix(b"Exif") {
                        self.taken = unpacked(packed).and_then(|block| when(&block));
                    }
                }
                _ => {}
            }
            self.size.is_some() && self.taken.is_some()
        });
        Some(())
    }

    /// The picture that begins with `first`.
    fn jxl_picture(&mut self, first: &[u8]) -> Option<()> {
        let mut bits = Bits {
            from: first.strip_prefix(PICTURE)?,
            at: 0,
        };
        let short = bits.says()?;
        let height = bits.side(short)?;
        let width = match bits.next(3)? {
            0 => bits.side(short)?,
            shape => width(height, shape)?,
        };
        self.size = Some((width, height));
        let plain = bits.says()?;
        if !plain && bits.says()? {
            self.turned = facts::is_quarter(bits.next(3)? + 1);
        }
        Some(())
    }
}
