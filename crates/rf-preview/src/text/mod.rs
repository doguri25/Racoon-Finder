//! Reads text files of any length (PRD VIEW-06), a few rows at a time.
//!
//! A [`TextFile`] keeps the file open and reads the parts that are asked for. A row is a line, or
//! a piece of one that is longer than 4,096 bytes, so that a file which is one line opens as any
//! other. Rows are asked for by where they begin in the file ([`Spot`]) and not by their number:
//! the start, the middle and the end show at once, whatever the file's length. Their line numbers
//! come from an index that [`TextFile::count_on`] makes bit by bit, 16 bytes for each 64 KB.
//!
//! Where a file is not counted yet, a row in the middle of it is found by the line end before it.
//! In a line of more than 1 MB there may be none near: the pieces it shows in are then other ones
//! than those the index finds later.
//!
//! All of it blocks: call it on a worker thread.

use std::ops::ControlFlow;

use encoding_rs::{Encoding, UTF_8};
use rf_vfs::{CancelToken, ReadStream};

mod find;
mod index;
mod shape;
mod source;

pub use find::Hit;

use index::Index;
use shape::{ENOUGH, PIECE, Shape, Span};
use source::Source;

/// How much is read at a time for the rows of a screen.
const NEAR: usize = 64 * 1024;
/// How much is read at a time while the file is counted or searched.
const FAR: usize = 1024 * 1024;
/// How much of the file one [`TextFile::count_on`] counts.
const TURN: u64 = 8 * 1024 * 1024;

/// Why a file cannot be read on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextError {
    /// It is shorter than it was when it was opened.
    Changed,
    /// It cannot be read any more.
    Gone,
    /// The [`CancelToken`] stopped it.
    Cancelled,
}

/// Where the rows that are asked for begin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// At this byte, where a row begins that was given before ([`Row::start`], [`Row::next`]).
    Row(u64),
    /// With the row that has this byte in it.
    Byte(u64),
}

/// A line of a file, or a piece of a long one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Where it begins in the file.
    pub start: u64,
    /// Where the next one begins.
    pub next: u64,
    /// The number of its line, from 1, once the file is counted up to here.
    pub line: Option<u64>,
    /// Whether its line begins with it.
    pub first: bool,
    /// Its text, without what ends the line. Bytes that are no characters are `�`.
    pub text: String,
}

/// A row on the way through the file.
#[derive(Clone, Copy, Debug)]
struct Walk {
    /// Where it begins.
    at: u64,
    /// How many lines begin before it, when that is known.
    lines: Option<u64>,
    /// Whether its line began before it.
    continues: bool,
}

impl Walk {
    /// The row after it.
    fn after(self, span: Span) -> Walk {
        Walk {
            at: self.at + wide(span.next),
            lines: self.lines.map(|lines| lines + u64::from(!self.continues)),
            continues: !span.ends,
        }
    }
}

/// A row that was read.
struct Found<'a> {
    walk: Walk,
    span: Span,
    /// The bytes of its text.
    bytes: &'a [u8],
    encoding: &'static Encoding,
}

impl Found<'_> {
    fn row(&self) -> Row {
        let Walk {
            at,
            lines,
            continues,
        } = self.walk;
        Row {
            start: at,
            next: at + wide(self.span.next),
            line: lines.map(|lines| lines + u64::from(!continues)),
            first: !continues,
            text: decoded(self.encoding, self.bytes),
        }
    }
}

/// An open text file.
#[derive(Debug)]
pub struct TextFile {
    source: Source,
    /// `None` while all that was read is ASCII, which is the same in every encoding that is told
    /// by itself: the first other byte tells.
    encoding: Option<&'static Encoding>,
    shape: Shape,
    /// Where the text begins: after the byte order mark.
    start: u64,
    index: Index,
}

impl TextFile {
    /// Opens the file that `stream` reads, in `encoding`, or in the one it seems to be in.
    /// `None` when it does not seem to be text, which it is not asked for a chosen encoding.
    pub fn open(
        stream: Box<dyn ReadStream>,
        encoding: Option<&'static Encoding>,
    ) -> Result<Option<TextFile>, TextError> {
        let mut source = Source::new(stream)?;
        let first = source.read(0, u64::MAX, NEAR)?;
        let whole = wide(first.len()) == source.length();
        let (told, mark) = if let Some(chosen) = encoding {
            let marked = Encoding::for_bom(&first).filter(|(marked, _)| *marked == chosen);
            (Some(chosen), marked.map_or(0, |(_, mark)| mark))
        } else {
            let Some((told, mark)) = rf_search::text_encoding(&first, whole) else {
                return Ok(None);
            };
            let (text, _) = told.decode_without_bom_handling(&first[mark..]);
            if is_no_text(&text) {
                return Ok(None);
            }
            ((!first.is_ascii()).then_some(told), mark)
        };
        let start = wide(mark);
        Ok(Some(TextFile {
            source,
            encoding: told,
            shape: Shape::of(told.unwrap_or(UTF_8)),
            start,
            index: Index::new(start),
        }))
    }

    /// The encoding it is read in: UTF-8 while there is nothing but ASCII.
    pub fn encoding(&self) -> &'static Encoding {
        self.encoding.unwrap_or(UTF_8)
    }

    /// Where its text begins: after a byte order mark.
    pub fn start(&self) -> u64 {
        self.start
    }

    /// Where it ends: how many bytes it had when it was opened.
    pub fn end(&self) -> u64 {
        self.source.length()
    }

    /// Whether another program has written to it since it was opened, as far as was read.
    pub fn is_stale(&self) -> bool {
        self.source.is_stale()
    }

    /// How many lines were counted so far.
    pub fn lines(&self) -> u64 {
        self.index.counted.lines.unwrap_or(0)
    }

    /// Whether all its lines were counted.
    pub fn is_counted(&self) -> bool {
        self.index.done
    }

    /// Counts the lines of the next part of the file, and gives whether that was the last.
    pub fn count_on(&mut self) -> Result<bool, TextError> {
        if self.index.done {
            return Ok(true);
        }
        let from = self.index.counted;
        let until = from.at + TURN;
        // The index is out of the way while the file is read.
        let mut index = std::mem::replace(&mut self.index, Index::new(from.at));
        let counted = self.each_row(from, u64::MAX, FAR, |found| {
            if found.walk.at >= until {
                return ControlFlow::Break(());
            }
            index.note(&found.walk);
            ControlFlow::Continue(())
        });
        self.index = index;
        self.index.counted = counted?;
        self.index.done = self.index.counted.at >= self.end();
        Ok(self.index.done)
    }

    /// Up to `count` rows from `from` on.
    pub fn rows(&mut self, from: Spot, count: usize) -> Result<Vec<Row>, TextError> {
        let (Spot::Row(at) | Spot::Byte(at)) = from;
        let mut walk = self.seat(at)?;
        if from == Spot::Row(at) && walk.at != at {
            // It began one of the pieces of a long line that were shown before the file was
            // counted.
            walk = Walk {
                at,
                lines: walk.lines.map(|lines| lines + u64::from(!walk.continues)),
                continues: true,
            };
        }
        let mut rows = Vec::new();
        self.each_row(walk, u64::MAX, NEAR, |found| {
            if rows.len() == count {
                return ControlFlow::Break(());
            }
            rows.push(found.row());
            ControlFlow::Continue(())
        })?;
        Ok(rows)
    }

    /// The last `count` rows before `at`, where a row begins or the file ends.
    pub fn rows_before(&mut self, at: u64, count: usize) -> Result<Vec<Row>, TextError> {
        let at = at.min(self.end());
        let mut back = wide(count.saturating_mul(128)).max(wide(2 * PIECE));
        loop {
            let from = self.stand(at.saturating_sub(back))?;
            let mut rows = Vec::new();
            self.each_row(from, at, NEAR, |found| {
                rows.push(found.row());
                ControlFlow::Continue(())
            })?;
            if rows.len() >= count || from.at <= self.start {
                return Ok(rows.split_off(rows.len().saturating_sub(count)));
            }
            back = back.saturating_mul(4);
        }
    }

    /// Where the line with this number, from 1, begins; `None` when it was not counted.
    pub fn line_start(&mut self, line: u64) -> Result<Option<u64>, TextError> {
        let Some(from) = self.index.before_line(line) else {
            return Ok(None);
        };
        let mut found = None;
        self.each_row(from, u64::MAX, NEAR, |Found { walk, .. }| {
            if !walk.continues && walk.lines == Some(line - 1) {
                found = Some(walk.at);
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        })?;
        Ok(found)
    }

    /// The text from `from` to `to`, where rows begin, as it is in the file, line ends and all.
    pub fn text(&mut self, from: u64, to: u64, cancel: &CancelToken) -> Result<String, TextError> {
        let mut bytes = Vec::new();
        let mut at = from;
        while at < to.min(self.end()) {
            checkpoint(cancel)?;
            let read = self.read(at, to, FAR)?;
            at += wide(read.len());
            bytes.extend(read);
        }
        Ok(decoded(self.encoding(), &bytes))
    }

    /// Reads as [`Source::read`] does, and tells the encoding by the first bytes that are not
    /// ASCII.
    fn read(&mut self, from: u64, end: u64, most: usize) -> Result<Vec<u8>, TextError> {
        let bytes = self.source.read(from, end, most)?;
        if self.encoding.is_none() && !bytes.is_ascii() {
            // A NUL far into a log makes it no other file.
            let told = rf_search::unmarked_encoding(&bytes, false).unwrap_or(UTF_8);
            self.encoding = Some(told);
            self.shape = Shape::of(told);
        }
        Ok(bytes)
    }

    /// Goes through the rows from `from` to `end`, or the end of the file, with the bytes of each,
    /// reading `step` bytes at a time. Gives the row that comes next: the one `each` broke at.
    fn each_row(
        &mut self,
        from: Walk,
        end: u64,
        step: usize,
        mut each: impl FnMut(Found<'_>) -> ControlFlow<()>,
    ) -> Result<Walk, TextError> {
        let end = end.min(self.end());
        let mut walk = from;
        while walk.at < end {
            let bytes = self.read(walk.at, end, step.max(ENOUGH))?;
            let last = walk.at + wide(bytes.len()) >= end;
            let mut rest = &bytes[..];
            while !rest.is_empty()
                && let Some(span) = self.shape.row(rest, last)
            {
                let found = Found {
                    walk,
                    span,
                    bytes: &rest[..span.text],
                    encoding: self.encoding(),
                };
                if each(found).is_break() {
                    return Ok(walk);
                }
                walk = walk.after(span);
                rest = &rest[span.next..];
            }
        }
        Ok(walk)
    }

    /// The row that has the byte at `at` in it; past the end of the file, the last one.
    fn seat(&mut self, at: u64) -> Result<Walk, TextError> {
        let at = at.min(self.end().saturating_sub(1)).max(self.start);
        let from = self.stand(at)?;
        self.each_row(from, u64::MAX, NEAR, |found| {
            if found.walk.at + wide(found.span.next) > at {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
    }

    /// A row that begins at `at` or before it, not far from it.
    fn stand(&mut self, at: u64) -> Result<Walk, TextError> {
        let start = Walk {
            at: self.start,
            lines: Some(0),
            continues: false,
        };
        if at <= self.start {
            return Ok(start);
        }
        if let Some(known) = self.index.before(at) {
            return Ok(known);
        }
        for back in [2 * PIECE, NEAR, FAR] {
            let from = self.whole(at.saturating_sub(wide(back)));
            if from <= self.start {
                return Ok(start);
            }
            let bytes = self.read(from, at, back)?;
            if let Some(line) = self.first_line(&bytes, at == self.end()) {
                return Ok(Walk {
                    at: from + wide(line),
                    lines: None,
                    continues: false,
                });
            }
        }
        // In the middle of a very long line: any character will do.
        let from = self.whole(at.saturating_sub(4));
        let bytes = self.read(from, u64::MAX, ENOUGH)?;
        let into = near(at - from).min(bytes.len());
        let into = into - into % self.shape.unit();
        let into = into - self.shape.into_character(&bytes, into);
        Ok(Walk {
            at: from + wide(into),
            lines: None,
            continues: true,
        })
    }

    /// `at`, or the byte before it, so that the characters of UTF-16 are not read askew.
    fn whole(&self, at: u64) -> u64 {
        let past = at.saturating_sub(self.start);
        at - past % wide(self.shape.unit())
    }

    /// Where the first line begins that begins in `bytes`, after the end of another one; `last`
    /// when nothing follows them.
    fn first_line(&self, bytes: &[u8], last: bool) -> Option<usize> {
        let mut at = 0;
        while at < bytes.len() {
            let span = self.shape.row(&bytes[at..], last)?;
            at += span.next;
            if span.ends {
                return (at < bytes.len()).then_some(at);
            }
        }
        None
    }
}

/// Whether `text` holds more control characters than text does: more than one in a hundred,
/// besides tabs, line ends, form feeds and escapes.
pub fn is_no_text(text: &str) -> bool {
    let mut all = 0_usize;
    let mut controls = 0_usize;
    for c in text.chars() {
        all += 1;
        if c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\u{c}' | '\u{1b}') {
            controls += 1;
        }
    }
    controls * 100 > all
}

fn decoded(encoding: &'static Encoding, bytes: &[u8]) -> String {
    let (text, _) = encoding.decode_without_bom_handling(bytes);
    text.into_owned()
}

fn checkpoint(cancel: &CancelToken) -> Result<(), TextError> {
    if cancel.is_cancelled() {
        Err(TextError::Cancelled)
    } else {
        Ok(())
    }
}

/// A length as a place in a file.
fn wide(length: usize) -> u64 {
    u64::try_from(length).unwrap_or(u64::MAX)
}

/// A distance in a file as a length.
fn near(distance: u64) -> usize {
    usize::try_from(distance).unwrap_or(usize::MAX)
}

// A row is shorter than a block, so that each block has one that begins in it.
const _: () = assert!(ENOUGH < 64 * 1024);
