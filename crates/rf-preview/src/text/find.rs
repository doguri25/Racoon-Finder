//! Finding text in an open file.

use std::ops::ControlFlow;

use rf_search::ContentPattern;
use rf_vfs::CancelToken;

use super::{FAR, Found, NEAR, TextError, TextFile, Walk, checkpoint, wide};

/// A place where a file matches: within the row that begins at `row`, `at` bytes into its text and
/// `len` long, both in UTF-8. In a line of several rows it may go on into the next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hit {
    pub row: u64,
    pub at: usize,
    pub len: usize,
}

/// The rows a part of the file has, one after another as the pattern sees them.
#[derive(Default)]
struct Part {
    text: String,
    /// Where each row begins in the file and in `text`.
    rows: Vec<(u64, usize)>,
}

impl Part {
    fn add(&mut self, found: &Found<'_>) {
        self.rows.push((found.walk.at, self.text.len()));
        let (text, _) = found.encoding.decode_without_bom_handling(found.bytes);
        self.text.push_str(&text);
        if found.span.ends {
            self.text.push('\n');
        }
    }
}

impl TextFile {
    /// The places that match in the next part of the file, about 1 MB from the row at `from` on and
    /// no further than the row at `end`, and where the part after it begins: `end`, or the end of
    /// the file, when this was the last.
    ///
    /// A search goes through the file by these, so that what is wanted sooner comes in between.
    pub fn hits_on(
        &mut self,
        pattern: &ContentPattern,
        from: u64,
        end: u64,
        cancel: &CancelToken,
    ) -> Result<(Vec<Hit>, u64), TextError> {
        let end = end.min(self.end());
        self.hits(pattern, from, end.min(from + wide(FAR)), end, cancel)
    }

    /// The places that match in the part of the file before the row at `until`, and where that part
    /// begins: the start of the text, when this was the first.
    pub fn hits_back(
        &mut self,
        pattern: &ContentPattern,
        until: u64,
        cancel: &CancelToken,
    ) -> Result<(Vec<Hit>, u64), TextError> {
        let until = until.min(self.end());
        if until <= self.start() {
            return Ok((Vec::new(), self.start()));
        }
        // It ends before `until`, so the row it is in is another one.
        let from = self
            .seat(until.saturating_sub(wide(FAR)).min(until - 1))?
            .at;
        let (hits, _) = self.hits(pattern, from, until, until, cancel)?;
        Ok((hits, from))
    }

    /// The places that match in the rows that begin from `from` to `until`, and where the next row
    /// begins. One begins at `from` and at `end`, whatever the rows before them would be: in a long
    /// line that was not counted, those that show are cut elsewhere than from its beginning.
    fn hits(
        &mut self,
        pattern: &ContentPattern,
        from: u64,
        until: u64,
        end: u64,
        cancel: &CancelToken,
    ) -> Result<(Vec<Hit>, u64), TextError> {
        checkpoint(cancel)?;
        let mut part = Part::default();
        // The row before and those after it, as far as they are of the same line, are looked at
        // too: a match may go on into them, and only a line begins with `^`.
        let before = self.rows_before(from, 1)?.pop();
        let first = Walk {
            at: before.map_or(from, |row| row.start),
            lines: None,
            continues: false,
        };
        let own = self.each_row(first, from, NEAR, |found| {
            part.add(&found);
            ControlFlow::Continue(())
        })?;
        let after = self.each_row_until(own, until, end, |found| part.add(found))?;
        let next = after.at;
        if after.continues {
            self.each_row(after, next + wide(NEAR), NEAR, |found| {
                if !found.walk.continues {
                    return ControlFlow::Break(());
                }
                part.add(&found);
                ControlFlow::Continue(())
            })?;
        }
        let places = pattern.places_unless(&part.text, cancel);
        let hits = places.ok_or(TextError::Cancelled)?.into_iter();
        let hits = hits.filter_map(|place| {
            let after = part
                .rows
                .partition_point(|(_, begins)| *begins <= place.start);
            let (row, begins) = *part.rows.get(after.checked_sub(1)?)?;
            (row >= from && row < next).then_some(Hit {
                row,
                at: place.start - begins,
                len: place.len(),
            })
        });
        Ok((hits.collect(), next))
    }
}
