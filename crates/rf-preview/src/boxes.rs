//! Boxes in boxes, each with its size and four letters: how MP4, `QuickTime`, HEIF and AVIF are
//! kept.

use std::io::{Read, Seek};

use crate::bounded::{Bounded, big, big_long};

/// The most boxes that are looked at.
const MOST_BOXES: u32 = 20_000;
/// The largest box that is read whole; those that are read here say little.
const LARGEST: u64 = 4096;

/// A box: its four letters, and where what it holds begins and ends.
#[derive(Clone, Copy)]
pub(crate) struct Part {
    pub(crate) kind: [u8; 4],
    begins: u64,
    ends: u64,
}

impl Part {
    /// The same without the first `count` bytes of what it holds.
    pub(crate) fn after(self, count: u64) -> Option<Part> {
        let begins = self.begins.checked_add(count)?;
        (begins <= self.ends).then_some(Part { begins, ..self })
    }
}

/// The boxes of a file.
pub(crate) struct Boxes<'f, 'a, R> {
    from: &'f mut Bounded<'a, R>,
    left: u32,
}

impl<'f, 'a, R: Read + Seek> Boxes<'f, 'a, R> {
    pub(crate) fn new(from: &'f mut Bounded<'a, R>) -> Self {
        Boxes {
            from,
            left: MOST_BOXES,
        }
    }

    /// The file itself, in which the outermost ones are.
    pub(crate) fn whole(&self) -> Part {
        Part {
            kind: *b"file",
            begins: 0,
            ends: self.from.length(),
        }
    }

    /// The first one of `kind` that is in no other.
    pub(crate) fn outermost(&mut self, kind: [u8; 4]) -> Option<Part> {
        self.find(self.whole(), kind)
    }

    /// The box at `at`, which is in one that ends at `end`.
    fn part(&mut self, at: u64, end: u64) -> Option<Part> {
        self.left = self.left.checked_sub(1)?;
        self.from.go_to(at);
        let head = self.from.next(8, 8)?;
        let kind = *head.last_chunk()?;
        let (size, begins) = match big(&head, 0)? {
            0 => (end.checked_sub(at)?, at + 8),
            1 => (big_long(&self.from.next(8, 8)?, 0)?, at + 16),
            size => (u64::from(size), at + 8),
        };
        let ends = at.checked_add(size)?.min(end);
        (ends >= begins).then_some(Part { kind, begins, ends })
    }

    /// Those in `outer`, one after the other, until `found` says that it is enough.
    pub(crate) fn each(&mut self, outer: Part, mut found: impl FnMut(&mut Self, Part) -> bool) {
        let mut at = outer.begins;
        while at < outer.ends
            && let Some(part) = self.part(at, outer.ends)
            && !found(self, part)
        {
            at = part.ends;
        }
    }

    pub(crate) fn find(&mut self, outer: Part, kind: [u8; 4]) -> Option<Part> {
        let mut first = None;
        self.each(outer, |_, part| {
            if part.kind == kind {
                first = Some(part);
            }
            first.is_some()
        });
        first
    }

    /// What `part` holds, or the first of it.
    pub(crate) fn bytes(&mut self, part: Part) -> Option<Vec<u8>> {
        self.first_of(part, LARGEST)
    }

    /// The first `most` bytes of what `part` holds, or all of it when that is less.
    pub(crate) fn first_of(&mut self, part: Part, most: u64) -> Option<Vec<u8>> {
        self.from.go_to(part.begins);
        self.from.next((part.ends - part.begins).min(most), most)
    }
}
