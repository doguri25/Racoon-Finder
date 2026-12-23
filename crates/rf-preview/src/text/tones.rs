//! What the words of a file mean in the language it is written in, for the rows that show.
//!
//! A comment or letters that go on over lines began above the rows: so they are read from the
//! start of the file, or from the nearest place where it is known what is open ([`Told::known`]).
//! Far into a file that was not read up to there, some lines before the rows have to do: what began
//! above those is not seen.

use std::ops::{ControlFlow, Range};

use super::{FAR, PIECE, Row, Spot, TextError, TextFile, Walk, decoded, wide};
use crate::shown::{Language, Reader, Span, Tone};

/// How much of a file is read before the rows, to know what is open where they begin.
const BEFORE: u64 = 1024 * 1024;
/// How far apart the places are where that is kept.
const APART: u64 = 64 * 1024;
/// How many rows are read before those that show, where nothing is known.
const GUESSED: usize = 200;
/// How many rows a line has at most whose words are told: 64 KB, or a little less.
const LONGEST: usize = 16;

/// A language, and what is open at some places of the file: before the line that begins there.
#[derive(Debug)]
pub(super) struct Told {
    language: &'static Language,
    /// By their places, from the start on.
    known: Vec<(u64, Reader)>,
}

/// The tones of a text that is made of `spans`.
pub(super) fn of(spans: &[Span]) -> Vec<(usize, Tone)> {
    let mut end = 0;
    let end_of = |span: &Span| {
        end += span.text.len();
        (end, span.tone)
    };
    spans.iter().map(end_of).collect()
}

/// What `tones` says of the part `range` of their text.
fn part(tones: &[(usize, Tone)], range: Range<usize>) -> Vec<(usize, Tone)> {
    let from = tones.partition_point(|(end, _)| *end <= range.start);
    let mut part = Vec::new();
    for (end, tone) in &tones[from..] {
        part.push(((*end).min(range.end) - range.start, *tone));
        if *end >= range.end {
            break;
        }
    }
    part
}

impl TextFile {
    /// It is written in `language`: [`tell`](Self::tell) knows its words from now on.
    pub fn speaks(&mut self, language: &'static Language) {
        self.told = Some(Told {
            language,
            known: vec![(self.start, Reader::new(language))],
        });
    }

    /// Tells what the words of `rows` mean, which follow each other in the file. A line of more
    /// rows than [`LONGEST`] stays as it is, and so does all of a file without a language.
    pub fn tell(&mut self, rows: &mut [Row]) -> Result<(), TextError> {
        let Some(mut told) = self.told.take() else {
            return Ok(());
        };
        let done = self.tell_with(&mut told, rows);
        self.told = Some(told);
        done
    }

    fn tell_with(&mut self, told: &mut Told, rows: &mut [Row]) -> Result<(), TextError> {
        let Some(first) = rows.first() else {
            return Ok(());
        };
        // The first row may go on with a line that begins above it, near or too far.
        let from = first.start;
        let begins = if first.first {
            Some(from)
        } else {
            let before = self.rows_before(from, LONGEST)?;
            let begins = before.iter().rev().find(|row| row.first);
            begins.map(|row| row.start)
        };
        let mut reader = self.open_at(begins.unwrap_or(from), told)?;
        let mut rest = rows;
        while !rest.is_empty() {
            let more = rest[1..].iter().take_while(|row| !row.first).count();
            let (line, after) = rest.split_at_mut(more + 1);
            rest = after;
            let start = if line[0].first {
                Some(line[0].start)
            } else {
                begins
            };
            // It is cut just below the most a row has.
            let is_short = line[0].next - line[0].start < wide(PIECE - 8);
            let whole = match start {
                None => None,
                Some(_) if line[0].first && more == 0 && is_short => {
                    Some((line[0].text.clone(), 0))
                }
                Some(start) => self.line_from(start, line[0].start)?,
            };
            let Some((text, mut at)) = whole else {
                continue;
            };
            let tones = of(&reader.line(&text));
            for row in line {
                row.tones = part(&tones, at..at + row.text.len());
                at += row.text.len();
            }
        }
        Ok(())
    }

    /// The text of the line that begins at `start`, to its end, and where in it that of the row at
    /// `row` begins; `None` when it is longer than [`LONGEST`].
    fn line_from(&mut self, start: u64, row: u64) -> Result<Option<(String, usize)>, TextError> {
        let rows = self.rows(Spot::Row(start), LONGEST + 1)?;
        let more = rows.iter().skip(1).take_while(|row| !row.first).count();
        if more == LONGEST {
            return Ok(None);
        }
        let rows = &rows[..rows.len().min(more + 1)];
        let before = rows.iter().take_while(|before| before.start < row);
        let before = before.map(|before| before.text.len()).sum();
        let text = rows.iter().map(|row| row.text.as_str()).collect();
        Ok(Some((text, before)))
    }

    /// The reader for the line that begins at `from`.
    fn open_at(&mut self, from: u64, told: &mut Told) -> Result<Reader, TextError> {
        let after = told.known.partition_point(|(at, _)| *at <= from);
        let near = after.checked_sub(1).map(|near| &told.known[near]);
        let near = near.filter(|(at, _)| from - at <= BEFORE);
        let is_known = near.is_some();
        let (at, mut reader) = if let Some((at, reader)) = near {
            (*at, reader.clone())
        } else {
            let rows = self.rows_before(from, GUESSED)?;
            let at = rows.iter().find(|row| row.first);
            let at = at.map_or(from, |row| row.start);
            (at, Reader::new(told.language))
        };
        let begins = Walk {
            at,
            lines: None,
            continues: false,
        };
        let mut last = at;
        let mut known = Vec::new();
        // The line so far, and its rows.
        let mut line = String::new();
        let mut count = 0;
        self.each_row(begins, from, FAR, |found| {
            if !found.walk.continues {
                (count, line) = (0, String::new());
                if is_known && found.walk.at - last >= APART {
                    last = found.walk.at;
                    known.push((last, reader.clone()));
                }
            }
            count += 1;
            if count <= LONGEST {
                line.push_str(&decoded(found.encoding, found.bytes));
                if found.span.ends {
                    reader.line(&line);
                }
            }
            ControlFlow::Continue(())
        })?;
        told.known.splice(after..after, known);
        Ok(reader)
    }
}
