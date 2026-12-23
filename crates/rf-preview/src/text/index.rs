//! How many lines come before each part of a file: enough to number any row without keeping the
//! place of each.

use super::{Walk, near, wide};

/// The part of a file one [`Mark`] stands for.
pub(super) const BLOCK: u64 = 64 * 1024;

/// The first row that begins in a block.
#[derive(Clone, Copy, Debug)]
struct Mark {
    /// How many lines begin before it.
    lines: u64,
    /// How far into the block it begins: a row is much shorter than a block.
    into: u16,
    continues: bool,
}

/// Where the first row of each block begins, as far as the file was counted.
#[derive(Debug)]
pub(super) struct Index {
    marks: Vec<Mark>,
    /// Up to where it was counted: the row that comes next.
    pub(super) counted: Walk,
    pub(super) done: bool,
}

impl Index {
    /// Of a file whose text begins at `start`.
    pub(super) fn new(start: u64) -> Index {
        Index {
            marks: Vec::new(),
            counted: Walk {
                at: start,
                lines: Some(0),
                continues: false,
            },
            done: false,
        }
    }

    /// Of a file of rows that are `row` bytes long each and end at `end`: there is nothing to count.
    pub(super) fn of_rows(end: u64, row: u64) -> Index {
        Index {
            marks: Vec::new(),
            counted: Walk {
                at: end,
                lines: Some(end.div_ceil(row)),
                continues: false,
            },
            done: true,
        }
    }

    /// Takes note of the row `walk` is at, which is the next one that is counted.
    pub(super) fn note(&mut self, walk: &Walk) {
        let block = wide(self.marks.len()) * BLOCK;
        let Some(into) = walk.at.checked_sub(block) else {
            return;
        };
        self.marks.push(Mark {
            lines: walk.lines.unwrap_or(0),
            into: u16::try_from(into).unwrap_or(u16::MAX),
            continues: walk.continues,
        });
    }

    /// The nearest row it knows that begins at `at` or before it; `None` past what was counted.
    pub(super) fn before(&self, at: u64) -> Option<Walk> {
        if at >= self.counted.at && !self.done {
            return None;
        }
        let block = near(at / BLOCK).min(self.marks.len().checked_sub(1)?);
        let found = self.walk(block)?;
        if found.at <= at {
            return Some(found);
        }
        self.walk(block.checked_sub(1)?)
    }

    /// The nearest row it knows before which fewer than `line` lines begin, and the next one it
    /// knows: the line with this number, from 1, begins between them. `None` when that line was not
    /// counted.
    pub(super) fn around_line(&self, line: u64) -> Option<(Walk, u64)> {
        if line == 0 || line > self.counted.lines? {
            return None;
        }
        let after = self.marks.partition_point(|mark| mark.lines < line);
        let until = self.walk(after).map_or(self.counted.at, |walk| walk.at);
        Some((self.walk(after.checked_sub(1)?)?, until))
    }

    fn walk(&self, block: usize) -> Option<Walk> {
        let mark = self.marks.get(block)?;
        Some(Walk {
            at: wide(block) * BLOCK + u64::from(mark.into),
            lines: Some(mark.lines),
            continues: mark.continues,
        })
    }
}
