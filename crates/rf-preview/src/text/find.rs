//! Finding text in an open file.

use std::ops::ControlFlow;

use rf_search::ContentPattern;
use rf_vfs::CancelToken;

use super::{FAR, NEAR, TextError, TextFile, Walk, checkpoint, wide};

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

impl TextFile {
    /// The first place that matches after `at` bytes of the text of the row at `row`; with `None`,
    /// from the beginning of that row on.
    pub fn hit_after(
        &mut self,
        pattern: &ContentPattern,
        row: u64,
        at: Option<usize>,
        cancel: &CancelToken,
    ) -> Result<Option<Hit>, TextError> {
        let mut from = row;
        while from < self.end() {
            let (hits, next) = self.hits(pattern, from, from + wide(FAR), cancel)?;
            let after = |hit: &Hit| hit.row > row || at.is_none_or(|at| hit.at > at);
            if let Some(hit) = hits.into_iter().find(after) {
                return Ok(Some(hit));
            }
            from = next;
        }
        Ok(None)
    }

    /// The last place that matches before `at` bytes of the text of the row at `row`.
    pub fn hit_before(
        &mut self,
        pattern: &ContentPattern,
        row: u64,
        at: usize,
        cancel: &CancelToken,
    ) -> Result<Option<Hit>, TextError> {
        // The row itself, and then what is before it.
        let mut until = row + 1;
        let mut from = row;
        loop {
            let (hits, _) = self.hits(pattern, from, until, cancel)?;
            let before = |hit: &Hit| hit.row < row || hit.at < at;
            if let Some(hit) = hits.into_iter().rfind(before) {
                return Ok(Some(hit));
            }
            if from <= self.start() {
                return Ok(None);
            }
            until = from;
            from = self.seat(from.saturating_sub(wide(FAR)))?.at;
        }
    }

    /// Goes through all places that match, some at a time, until `each` has enough.
    pub fn each_hit(
        &mut self,
        pattern: &ContentPattern,
        cancel: &CancelToken,
        mut each: impl FnMut(Vec<Hit>) -> ControlFlow<()>,
    ) -> Result<(), TextError> {
        let mut from = self.start();
        while from < self.end() {
            let (hits, next) = self.hits(pattern, from, from + wide(FAR), cancel)?;
            if !hits.is_empty() && each(hits).is_break() {
                break;
            }
            from = next;
        }
        Ok(())
    }

    /// The places that match in the rows that begin from `from`, where one begins, to `until`, and
    /// where the next row begins.
    fn hits(
        &mut self,
        pattern: &ContentPattern,
        from: u64,
        until: u64,
        cancel: &CancelToken,
    ) -> Result<(Vec<Hit>, u64), TextError> {
        checkpoint(cancel)?;
        // The row before and those after it, as far as they are of the same line, are looked at
        // too: a match may go on into them, and only a line begins with `^`.
        let before = self.rows_before(from, 1)?.pop();
        let first = before.map_or(from, |row| row.start);
        let mut part = Part::default();
        let mut next = None;
        let begin = Walk {
            at: first,
            lines: None,
            continues: false,
        };
        self.each_row(begin, u64::MAX, FAR, |found| {
            let at = found.walk.at;
            if at >= until {
                let next = *next.get_or_insert(at);
                if !found.walk.continues || at - next >= wide(NEAR) {
                    return ControlFlow::Break(());
                }
            }
            part.rows.push((at, part.text.len()));
            let (text, _) = found.encoding.decode_without_bom_handling(found.bytes);
            part.text.push_str(&text);
            if found.span.ends {
                part.text.push('\n');
            }
            ControlFlow::Continue(())
        })?;
        let hits = pattern
            .places_in(&part.text)
            .into_iter()
            .filter_map(|place| {
                let after = part
                    .rows
                    .partition_point(|(_, begins)| *begins <= place.start);
                let (row, begins) = *part.rows.get(after.checked_sub(1)?)?;
                (row >= from && row < until).then_some(Hit {
                    row,
                    at: place.start - begins,
                    len: place.len(),
                })
            });
        Ok((hits.collect(), next.unwrap_or(self.end())))
    }
}
