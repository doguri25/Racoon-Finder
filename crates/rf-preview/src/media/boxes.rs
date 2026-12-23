//! How long what is in MP4, `QuickTime` and their kin is, and how large its pictures are.

use std::io::{Read, Seek};
use std::time::Duration;

use super::Media;
use crate::bounded::{Bounded, big, big_long};
use crate::boxes::{Boxes, Part};

/// How long it is, and how large its pictures are.
pub(super) fn read<R: Read + Seek>(from: &mut Bounded<'_, R>) -> Media {
    let mut boxes = Boxes::new(from);
    let mut media = Media::default();
    if let Some(film) = boxes.outermost(*b"moov") {
        media.length = boxes.length(film);
        media.size = boxes.size(film);
    }
    media
}

impl<R: Read + Seek> Boxes<'_, '_, R> {
    fn length(&mut self, film: Part) -> Option<Duration> {
        let head = self.find(film, *b"mvhd")?;
        let head = self.bytes(head)?;
        let long = *head.first()? == 1;
        let (parts, count) = if long {
            (big(&head, 20)?, big_long(&head, 24)?)
        } else {
            (big(&head, 12)?, u64::from(big(&head, 16)?))
        };
        let unknown = if long { u64::MAX } else { u64::from(u32::MAX) };
        if count != 0 && count != unknown {
            return in_parts(count, parts);
        }
        // What was made to be sent piece by piece says it here, if at all.
        let more = self.find(film, *b"mvex")?;
        let head = self.find(more, *b"mehd")?;
        let head = self.bytes(head)?;
        let count = if *head.first()? == 1 {
            big_long(&head, 4)?
        } else {
            u64::from(big(&head, 4)?)
        };
        in_parts(count, parts)
    }

    /// The size of the first track that has pictures.
    fn size(&mut self, film: Part) -> Option<(u32, u32)> {
        let mut size = None;
        self.each(film, |boxes, part| {
            if part.kind == *b"trak" {
                size = boxes.size_of_track(part);
            }
            size.is_some()
        });
        size
    }

    fn size_of_track(&mut self, track: Part) -> Option<(u32, u32)> {
        let inner = self.find(track, *b"mdia")?;
        let kind = self.find(inner, *b"hdlr")?;
        if self.bytes(kind)?.get(8..12)? != b"vide" {
            return None;
        }
        let head = self.find(track, *b"tkhd")?;
        let head = self.bytes(head)?;
        let turn = if *head.first()? == 1 { 52 } else { 40 };
        // Whole pixels are the upper half of these.
        let (width, height) = (big(&head, turn + 36)? >> 16, big(&head, turn + 40)? >> 16);
        let part = |at: usize| Some(big(&head, turn + at)?.cast_signed().unsigned_abs());
        // What goes to the right in the picture goes down or up on the screen.
        let turned = part(4)? > part(0)?;
        let size = if turned {
            (height, width)
        } else {
            (width, height)
        };
        (width > 0 && height > 0).then_some(size)
    }
}

/// `count` parts, of which a second has `parts`.
fn in_parts(count: u64, parts: u32) -> Option<Duration> {
    let parts = u64::from(parts);
    let rest = count.checked_rem(parts)?;
    let nanos = rest.checked_mul(1_000_000_000)? / parts;
    Some(Duration::new(count / parts, u32::try_from(nanos).ok()?))
}
