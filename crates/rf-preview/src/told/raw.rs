//! The raw files of cameras that are no plain TIFF.

use std::io::{Read, Seek};

use crate::bounded::{Bounded, big};
use crate::boxes::Boxes;
use crate::facts::{self, tag};
use crate::tags::{Entry, Tags};

use super::heads::{Head, big_short, size};

/// The mark that Canon gave the box its cameras write what they know into.
const CANON: [u8; 16] = [
    0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48,
];

/// Whether a file that begins with `first` is a RAF.
pub(super) fn is_of_fujifilm(first: &[u8]) -> bool {
    first.starts_with(facts::FUJIFILM)
}

/// Whether a file that begins with `first` is a CR3.
pub(super) fn is_of_canon(first: &[u8]) -> bool {
    first
        .get(4..)
        .is_some_and(|first| first.starts_with(b"ftypcrx "))
}

/// How large the photo of an RW2 is, whose first directory is `first`: the part of the sensor that
/// is used.
pub(super) fn size_of_panasonic(first: Tags<'_>) -> Option<(u32, u32)> {
    let border = |tag| first.entry(0, tag)?.number();
    let (top, left, bottom, right) = (border(4)?, border(5)?, border(6)?, border(7)?);
    Some((right.checked_sub(left)?, bottom.checked_sub(top)?))
}

/// How large the photo of a RAF is, as the list at `at` says.
fn size_of_fujifilm<R: Read + Seek>(from: &mut Bounded<'_, R>, at: u64) -> Option<(u32, u32)> {
    const MOST: u32 = 256;
    const SIZE: u32 = 0x0111;
    from.go_to(at);
    let count = big(&from.next(4, 4)?, 0)?;
    for _ in 0..count.min(MOST) {
        let head = from.next(4, 4)?;
        let value = from.next(big_short(&head, 2)?.into(), u16::MAX.into())?;
        if big_short(&head, 0)? == SIZE {
            // The height comes first.
            return Some((big_short(&value, 2)?, big_short(&value, 0)?));
        }
    }
    None
}

impl Head {
    /// A RAF: a small JPEG that carries what the camera wrote, and a list of its own.
    pub(super) fn fujifilm<R: Read + Seek>(&mut self, from: &mut Bounded<'_, R>) -> Option<()> {
        from.go_to(u64::try_from(facts::FUJIFILM_PLACES).ok()?);
        // Where the JPEG is, how long it is, and where the list is.
        let places = from.next(12, 12)?;
        self.jpeg(from, big(&places, 0)?.into());
        self.size = size_of_fujifilm(from, big(&places, 8)?.into()).or(self.size);
        Some(())
    }

    /// A CR3: boxes as those of a film, one of which holds the directories of a TIFF, each as a
    /// block of its own.
    pub(super) fn canon<R: Read + Seek>(&mut self, from: &mut Bounded<'_, R>) -> Option<()> {
        let mut boxes = Boxes::new(from);
        let film = boxes.outermost(*b"moov")?;
        let mut camera = None;
        boxes.each(film, |boxes, part| {
            let is_it = &part.kind == b"uuid"
                && boxes
                    .first_of(part, 16)
                    .is_some_and(|mark| mark == CANON.as_slice());
            if is_it {
                camera = part.after(16);
            }
            is_it
        });
        boxes.each(camera?, |boxes, part| {
            if !matches!(&part.kind, b"CMT1" | b"CMT2") {
                return false;
            }
            let block = boxes.bytes(part).unwrap_or_default();
            let Some((tags, first)) = Tags::of(&block).and_then(|tags| Some((tags, tags.first()?)))
            else {
                return false;
            };
            if &part.kind == b"CMT2" {
                self.taken = facts::taken(tags, first);
                return true;
            }
            self.size = size(tags, first, (256, 257));
            self.camera = facts::camera_of(tags, first);
            let turn = tags.entry(first, tag::TURN);
            self.turned = turn.and_then(Entry::number).is_some_and(facts::is_quarter);
            false
        });
        Some(())
    }
}
