//! A text as it is looked through: its letters without the blanks between them, each with its place.
//!
//! The same number or name comes in many writings: with the wide digits of an input method, with one of a
//! dozen dashes, spread out over a cell, cut by the end of a line, or with something in it that nobody
//! sees. [`Folded`] has one writing for all of them. What was between two letters is kept beside the
//! second one ([`Gap`]), and so is the place of each in the text that was given, so that a hit can be
//! told in that text and not in this one.

use std::collections::HashMap;
use std::ops::Range;

use unicode_normalization::char::{compose, decompose_canonical};

use crate::key::{is_syllable, is_unseen, narrow};
use crate::letters::{LIKE_A_DOT, LIKE_A_HYPHEN};

/// After how many letters it is asked again whether anybody still waits.
pub(crate) const STEP: usize = 1 << 14;
/// The most lines without a tab that a table goes on behind: a cell of several lines makes each cell of
/// its row a line.
const MOST_BETWEEN: usize = 12;

/// What was between a letter and the one before it. A larger one holds the smaller ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Gap {
    None,
    /// Only what nobody sees.
    Unseen,
    Space,
    /// The end of one line.
    Line,
    /// The end of a cell, in the same row.
    Cell,
    /// An empty line, or several.
    Blank,
}

#[derive(Clone, Copy)]
pub(crate) struct Letter {
    /// Where it begins in the text, in bytes.
    pub(crate) at: usize,
    /// In small letters, narrow, and with one sign for all dashes.
    pub(crate) c: char,
    /// How many bytes of the text it is made of.
    len: u8,
    pub(crate) gap: Gap,
}

/// A cell of a row, or a line that is none. Never an empty one.
#[derive(Clone, Copy)]
pub(crate) struct Part {
    pub(crate) from: usize,
    pub(crate) to: usize,
    /// How many tabs stand before it in its line.
    pub(crate) column: usize,
    /// Its place in [`Folded::rows`], when its line is a row.
    pub(crate) row: Option<usize>,
}

/// A line whose cells are parted by tabs.
pub(crate) struct Row {
    pub(crate) parts: Range<usize>,
    /// Which line of the text it is, counted from zero.
    pub(crate) line: usize,
    tabs: usize,
    /// Rows of one table have the same.
    pub(crate) table: usize,
}

#[derive(Default)]
pub(crate) struct Folded {
    pub(crate) letters: Vec<Letter>,
    pub(crate) parts: Vec<Part>,
    pub(crate) rows: Vec<Row>,
}

impl Folded {
    /// Folds `text`. In a grid each line is a row; elsewhere those with a tab are. `None` when `cancel`
    /// says so.
    pub(crate) fn of(text: &str, is_grid: bool, cancel: &dyn Fn() -> bool) -> Option<Folded> {
        let mut maker = Maker {
            is_grid,
            ..Maker::default()
        };
        let mut before = '\0';
        for (count, (at, c)) in text.char_indices().enumerate() {
            if count % STEP == 0 && cancel() {
                return None;
            }
            match c {
                '\n' if before == '\r' => {}
                '\n' | '\r' => maker.end_line(),
                // In the cells of a grid they are blanks: its lines are counted.
                '\u{B}' | '\u{C}' | '\u{85}' | '\u{2028}' | '\u{2029}' if !is_grid => {
                    maker.end_line();
                }
                '\t' => maker.end_cell(),
                _ if c.is_whitespace() => maker.gap = maker.gap.max(Gap::Space),
                _ if !is_syllable(c) && is_unseen(c) => maker.gap = maker.gap.max(Gap::Unseen),
                _ => maker.put(at, c),
            }
            before = c;
        }
        maker.end_line();
        if !is_grid {
            tables(&mut maker.folded);
        }
        Some(maker.folded)
    }

    /// The letters of a word that the text is searched for.
    pub(crate) fn word(word: &str) -> Folded {
        Folded::of(word, false, &|| false).unwrap_or_default()
    }

    /// The bytes of the text that the letters `from..to` stand for.
    pub(crate) fn place(&self, from: usize, to: usize) -> Range<usize> {
        let begin = self.letters.get(from).map_or(0, |letter| letter.at);
        let last = to.checked_sub(1).and_then(|last| self.letters.get(last));
        let end = last.map_or(begin, |last| last.at + usize::from(last.len));
        begin..end.max(begin)
    }

    /// The part that the letter `at` is in, by its place among them.
    pub(crate) fn part_at(&self, at: usize) -> usize {
        let behind = self.parts.partition_point(|part| part.from <= at);
        behind.saturating_sub(1)
    }

    /// The letter before `at` when nothing stands between them, and the same for the one at `at`.
    pub(crate) fn joined_before(&self, at: usize) -> Option<char> {
        let gap = self.letters.get(at)?.gap;
        let before = self.letters.get(at.checked_sub(1)?)?;
        (gap <= Gap::Unseen).then_some(before.c)
    }

    pub(crate) fn joined_behind(&self, at: usize) -> Option<char> {
        let letter = self.letters.get(at)?;
        (at > 0 && letter.gap <= Gap::Unseen).then_some(letter.c)
    }

    /// Whether `word` ends before `at`, with no more than `most` between its letters and behind it. Gives
    /// its beginning.
    pub(crate) fn ends_with(&self, at: usize, word: &str, most: Gap) -> Option<usize> {
        let mut from = at;
        for c in word.chars().rev() {
            if self.letters.get(from).is_some_and(|next| next.gap > most) {
                return None;
            }
            from = from.checked_sub(1)?;
            if self.letters[from].c != c {
                return None;
            }
        }
        Some(from)
    }

    /// Whether `word` begins at `at`, with no more than `most` before each of its letters. Gives its end.
    pub(crate) fn begins_with(&self, at: usize, word: &str, most: Gap) -> Option<usize> {
        let mut to = at;
        for c in word.chars() {
            let letter = self.letters.get(to)?;
            if letter.c != c || letter.gap > most {
                return None;
            }
            to += 1;
        }
        Some(to)
    }

    /// The widest gap between the letters `from..to`, without that before the first.
    pub(crate) fn widest(&self, from: usize, to: usize) -> Gap {
        let within = self.letters.get(from + 1..to).unwrap_or_default();
        within
            .iter()
            .map(|letter| letter.gap)
            .max()
            .unwrap_or(Gap::None)
    }

    /// Whether somebody wrote one of the letters `from..to` in parts, or with something unseen in it.
    pub(crate) fn is_split(&self, from: usize, to: usize) -> bool {
        let letters = self.letters.get(from..to).unwrap_or_default();
        letters
            .iter()
            .any(|letter| is_syllable(letter.c) && usize::from(letter.len) != letter.c.len_utf8())
    }
}

/// Folds one text.
struct Maker {
    folded: Folded,
    is_grid: bool,
    gap: Gap,
    line: usize,
    column: usize,
    /// The first part of the line at work, and whether a part is at work.
    first: usize,
    is_in_part: bool,
}

impl Default for Maker {
    fn default() -> Maker {
        Maker {
            folded: Folded::default(),
            is_grid: false,
            gap: Gap::Space,
            line: 0,
            column: 0,
            first: 0,
            is_in_part: false,
        }
    }
}

impl Maker {
    fn put(&mut self, at: usize, c: char) {
        if self.gap <= Gap::Unseen && self.join(at, c) {
            return;
        }
        let to = self.folded.letters.len() + 1;
        // All of them have four bytes at the most.
        let len = u8::try_from(c.len_utf8()).unwrap_or(4);
        self.folded.letters.push(Letter {
            at,
            c: plain(c),
            len,
            gap: self.gap,
        });
        self.gap = Gap::None;
        match self.folded.parts.last_mut().filter(|_| self.is_in_part) {
            Some(part) => part.to = to,
            None => self.folded.parts.push(Part {
                from: to - 1,
                to,
                column: self.column,
                row: None,
            }),
        }
        self.is_in_part = true;
    }

    /// Joins `c` to the letter before it when both are parts of one syllable.
    fn join(&mut self, at: usize, c: char) -> bool {
        if !matches!(c, '\u{1161}'..='\u{11C2}') {
            return false;
        }
        let Some(last) = self.folded.letters.last_mut() else {
            return false;
        };
        // A syllable that was written as one is one on the screen too when something unseen follows it.
        let is_whole = is_syllable(last.c) && usize::from(last.len) == last.c.len_utf8();
        if is_whole && self.gap == Gap::Unseen {
            return false;
        }
        let Some(joined) = compose(last.c, c) else {
            return false;
        };
        let Ok(len) = u8::try_from(at + c.len_utf8() - last.at) else {
            return false;
        };
        (last.c, last.len) = (joined, len);
        self.gap = Gap::None;
        true
    }

    fn end_cell(&mut self) {
        self.column += 1;
        self.is_in_part = false;
        if self.gap < Gap::Line {
            self.gap = Gap::Cell;
        }
    }

    fn end_line(&mut self) {
        let parts = self.first..self.folded.parts.len();
        if !parts.is_empty() && (self.is_grid || self.column > 0) {
            let row = self.folded.rows.len();
            for part in &mut self.folded.parts[parts.clone()] {
                part.row = Some(row);
            }
            self.folded.rows.push(Row {
                parts: parts.clone(),
                line: self.line,
                tabs: self.column,
                table: 0,
            });
        }
        self.gap = match self.gap {
            Gap::Line | Gap::Blank => Gap::Blank,
            _ => Gap::Line,
        };
        self.first = parts.end;
        self.line += 1;
        self.column = 0;
        self.is_in_part = false;
    }
}

/// Tells which rows are of one table. A text has several, and the words over the columns of one say
/// nothing about the next.
fn tables(folded: &mut Folded) {
    let letters = &folded.letters;
    let parts = &folded.parts;
    let has_digit = |row: &Row| {
        let parts = parts.get(row.parts.clone()).unwrap_or_default();
        let letters = parts
            .iter()
            .filter_map(|part| letters.get(part.from..part.to));
        letters.flatten().any(|letter| letter.c.is_ascii_digit())
    };
    let mut table = 0;
    let mut before: Option<(usize, usize)> = None;
    for row in &mut folded.rows {
        if let Some((end, tabs)) = before {
            let between = row.parts.start.saturating_sub(end);
            let goes_on =
                between == 0 || (between <= MOST_BETWEEN && row.tabs == tabs && has_digit(row));
            table += usize::from(!goes_on);
        }
        row.table = table;
        before = Some((row.parts.end, row.tabs));
    }
}

/// `c` in the one writing that all are compared in.
fn plain(c: char) -> char {
    if is_syllable(c) {
        return c;
    }
    match narrow(c) {
        // Korean keyboards have letters that look like a hyphen and a dot and are typed for them.
        '\u{2010}'..='\u{2015}'
        | '\u{2043}'
        | '\u{2212}'
        | '\u{2500}'
        | '\u{2501}'
        | '\u{30FC}'
        | LIKE_A_HYPHEN
        | '\u{FE58}'
        | '\u{FE63}'
        | '\u{FF70}' => '-',
        '\u{B7}' | '\u{2022}' | '\u{2024}' | '\u{2027}' | '\u{2219}' | '\u{22C5}' | '\u{30FB}'
        | LIKE_A_DOT | '\u{FF65}' => '\u{B7}',
        '\u{223C}' | '\u{2053}' | '\u{301C}' | '\u{2DC}' => '~',
        '\u{2018}' | '\u{2019}' | '\u{2BC}' | '`' => '\'',
        c => {
            let mut small = c.to_lowercase();
            match (small.next(), small.next()) {
                (Some(small), None) => bare(small),
                _ => c,
            }
        }
    }
}

/// The small letter `c` without what stands over or under it. One writes `Nguyễn` and another `Nguyen`.
fn bare(c: char) -> char {
    match c {
        '\u{111}' => 'd',
        '\u{DF}'..='\u{24F}' | '\u{1E00}'..='\u{1EFF}' => {
            let mut first = None;
            decompose_canonical(c, |part| first = first.or(Some(part)));
            first.filter(char::is_ascii_alphabetic).unwrap_or(c)
        }
        _ => c,
    }
}

/// Words that a text is searched for, each with what it means.
pub(crate) struct Lexicon<T> {
    /// In the order of their letters, so that those which begin alike stand together.
    words: Vec<(Vec<char>, T)>,
    fronts: HashMap<char, Range<usize>>,
    /// A bit for each first letter: most letters of a text begin no word.
    is_front: Vec<u64>,
}

impl<T> Lexicon<T> {
    /// Of several equal words the first one is kept.
    pub(crate) fn new(words: impl IntoIterator<Item = (Vec<char>, T)>) -> Lexicon<T> {
        let mut words: Vec<_> = words
            .into_iter()
            .filter(|(word, _)| !word.is_empty())
            .collect();
        words.sort_by(|one, other| one.0.cmp(&other.0));
        words.dedup_by(|later, first| later.0 == first.0);
        let mut fronts: HashMap<char, Range<usize>> = HashMap::new();
        let mut is_front = vec![0; 1 << 10];
        for (at, (word, _)) in words.iter().enumerate() {
            fronts.entry(word[0]).or_insert(at..at).end = at + 1;
            let (place, bit) = bit(word[0]);
            is_front[place] |= bit;
        }
        Lexicon {
            words,
            fronts,
            is_front,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.words.len()
    }

    /// Puts into `found` the words that begin at the letter `at`, the longest last. No gap within one is
    /// wider than `most`.
    pub(crate) fn at<'a>(
        &'a self,
        letters: &[Letter],
        at: usize,
        most: Gap,
        found: &mut Vec<&'a (Vec<char>, T)>,
    ) {
        found.clear();
        let Some(first) = letters.get(at) else {
            return;
        };
        let (place, bit) = bit(first.c);
        if self.is_front[place] & bit == 0 {
            return;
        }
        let Some(mut range) = self.fronts.get(&first.c).cloned() else {
            return;
        };
        for depth in 1.. {
            let words = &self.words[range.clone()];
            let Some(word) = words.first() else {
                return;
            };
            if word.0.len() == depth {
                found.push(word);
                range.start += 1;
            }
            let Some(next) = letters.get(at + depth).filter(|next| next.gap <= most) else {
                return;
            };
            // Those that go on with this letter. They are all longer than `depth`.
            let words = &self.words[range.clone()];
            let from = words.partition_point(|(word, _)| word[depth] < next.c);
            let to = words.partition_point(|(word, _)| word[depth] <= next.c);
            range = range.start + from..range.start + to;
        }
    }
}

/// Where the bit of `c` is. A few letters share one.
fn bit(c: char) -> (usize, u64) {
    let number = u32::from(c) as usize & 0xFFFF;
    (number >> 6, 1 << (number & 63))
}
