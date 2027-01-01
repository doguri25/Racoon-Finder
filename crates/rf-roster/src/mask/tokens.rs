//! Tokens in a text: one of the words of the app with a number, as in `학생1`.
//!
//! What goes out and what comes back is read by the same rules. So what looks like a token in a text of the
//! person's is seen before it goes, and nothing that was no token becomes one on its way.

use std::ops::Range;

use unicode_normalization::UnicodeNormalization as _;

use crate::key::{is_syllable, is_unseen, narrow};
use crate::names::may_follow_number;
use crate::particle::{Count, LONGEST, count};

/// What is joined to the numbers of things: `1.5`, `1~2`, `1-2`.
const GOES_ON: [char; 7] = ['.', ',', '~', '-', '/', ':', '^'];

/// The words that tokens begin with.
pub(super) struct Words {
    /// Each once and the longest first, in the letters they are compared in.
    all: Vec<Vec<char>>,
    /// As they are written.
    shown: Vec<String>,
}

/// A word and a number in a text.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Read {
    pub(super) word: usize,
    /// Where the word begins.
    pub(super) from: usize,
    /// `None` for a number that no token has: `01`.
    pub(super) number: Option<u32>,
    /// A blank stands before the number. Then it may be one in a text as well: `학생 3`.
    pub(super) is_spaced: bool,
    /// Whether what follows says that it is a number of things, or something else that is no token.
    pub(super) count: Count,
    /// More text could change that.
    pub(super) is_open: bool,
}

/// What stands behind a place in a text that goes on with a token.
#[derive(Clone, Copy)]
pub(super) struct Next {
    /// Where the text ends, and the word of the token there.
    pub(super) at: usize,
    pub(super) word: Option<usize>,
}

impl Read {
    /// Whether it is no token. What may be one or a count is a count when it is written with a blank, as
    /// most of them are: `학생 1인`.
    pub(super) fn is_other(&self) -> bool {
        match self.count {
            Count::No => false,
            Count::Either => self.is_spaced,
            Count::Yes => true,
        }
    }

    /// Whether a text may have it of itself, as a heading or a count: `학생 1`, `번호1번`.
    pub(super) fn is_common(&self) -> bool {
        self.is_spaced || self.count == Count::Either
    }
}

impl Words {
    /// The words, and the place of each of `words` among them. A word is kept with its letters alone: with
    /// a blank or a digit in it, its token could not be read.
    pub(super) fn new<const COUNT: usize>(words: [String; COUNT]) -> (Words, [usize; COUNT]) {
        let words = words.map(|word| {
            let word: String = word.nfc().filter(|c| c.is_alphabetic()).collect();
            if word.is_empty() {
                "N".to_owned()
            } else {
                word
            }
        });
        let compared = |word: &str| word.chars().map(same).collect::<Vec<char>>();
        let mut all: Vec<(Vec<char>, String)> = words
            .iter()
            .map(|word| (compared(word), word.clone()))
            .collect();
        all.sort_by(|(one, _), (other, _)| {
            let by_length = other.len().cmp(&one.len());
            by_length.then_with(|| one.cmp(other))
        });
        all.dedup_by(|(later, _), (first, _)| later == first);
        let (all, shown): (Vec<Vec<char>>, Vec<String>) = all.into_iter().unzip();
        let places = words.map(|word| {
            let word = compared(&word);
            all.iter().position(|one| *one == word).unwrap_or_default()
        });
        (Words { all, shown }, places)
    }

    /// The word at `place` as it is written.
    pub(super) fn shown(&self, place: usize) -> &str {
        self.shown.get(place).map_or("", |word| word)
    }

    pub(super) fn len(&self) -> usize {
        self.all.len()
    }

    /// Reads what stands at the digits `digits` of `text`, whose letters before `floor` are of something
    /// else. `None` when no word is before them.
    pub(super) fn read(
        &self,
        text: &str,
        floor: usize,
        digits: &Range<usize>,
        next: Next,
    ) -> Option<Read> {
        let front = part(text, floor, digits.start);
        let number = number(part(text, digits.start, digits.end));
        let (joined, is_open) = self.joined(text, digits.end, next);
        let count = count(&joined);
        if let Some((word, from)) = self.ending(front.trim_end_matches(is_unseen_sign)) {
            return Some(Read {
                word,
                from: floor + from,
                number,
                is_spaced: false,
                count,
                is_open,
            });
        }
        let front = front.strip_suffix(is_blank)?;
        let (word, from) = self.ending(front)?;
        let is_part = part(front, 0, from).ends_with(char::is_alphanumeric);
        let (goes_on, more) = if joined.is_empty() {
            self.goes_on(text, digits.end, next)
        } else {
            (count == Count::No && !may_follow_number(&joined), false)
        };
        Some(Read {
            word,
            from: floor + from,
            number,
            is_spaced: true,
            count: if is_part || goes_on {
                Count::Yes
            } else {
                count
            },
            is_open: is_open || more,
        })
    }

    /// Whether the number before `at`, to which no syllable is joined, is one of something else, and whether
    /// more text could change that.
    fn goes_on(&self, text: &str, at: usize, next: Next) -> (bool, bool) {
        let rest = part(text, at, next.at);
        let mut letters = rest.chars();
        let is_end = |letter: Option<char>| letter.is_none() && next.word.is_none();
        match letters.next() {
            Some(c) if is_blank(c) => {
                let (joined, is_open) = self.joined(text, at + c.len_utf8(), next);
                (count(&joined) != Count::No, is_open)
            }
            Some(c) if GOES_ON.contains(&narrow(c)) => {
                let behind = letters.next();
                (behind.is_some_and(is_digit), is_end(behind))
            }
            Some(c) => (c.is_alphabetic(), false),
            None => (false, is_end(None)),
        }
    }

    /// The syllables that stand joined at `at`, when they are not too many for anything that is known, and
    /// whether the text ends with them.
    fn joined(&self, text: &str, at: usize, next: Next) -> (String, bool) {
        let rest = part(text, at, next.at);
        let mut joined: String = rest
            .chars()
            .take_while(|c| is_syllable(*c))
            .take(LONGEST + 1)
            .collect();
        let is_end = joined.len() == rest.len();
        if is_end && let Some(word) = next.word {
            let word = self.all[word].iter();
            joined.extend(word.take_while(|c| is_syllable(**c)));
        }
        if joined.chars().count() > LONGEST {
            return (String::new(), false);
        }
        (joined, is_end && next.word.is_none())
    }

    /// How many bytes behind a token at `at` would be read as a part of it, or would make a count of it.
    pub(super) fn grown(&self, text: &str, at: usize, next: Next) -> usize {
        let rest = part(text, at, next.at);
        let digits = rest.trim_start_matches(is_unseen_sign);
        let after = digits.trim_start_matches(is_digit);
        if after.len() < digits.len() {
            return rest.len() - after.len();
        }
        let (joined, _) = self.joined(text, at, next);
        if count(&joined) == Count::Yes {
            // With the word of the next token it would be none.
            joined.len().min(rest.len())
        } else {
            0
        }
    }

    /// How many bytes at the end of `front` would make another word of `word` behind them.
    pub(super) fn grown_before(&self, front: &str, word: usize) -> usize {
        let own = &self.all[word];
        let longer = self.all.iter().filter(|longer| longer.len() > own.len());
        let fronts = longer.filter_map(|longer| longer.strip_suffix(&own[..]));
        for before in fronts {
            if let Some(from) = ends(front, before) {
                return front.len() - from;
            }
        }
        if is_latin(own[0]) {
            front.len() - front.trim_end_matches(is_latin).len()
        } else {
            0
        }
    }

    /// The longest word that `text` ends with, and where it begins.
    fn ending(&self, text: &str) -> Option<(usize, usize)> {
        let mut words = self.all.iter().enumerate();
        words.find_map(|(at, word)| {
            let from = ends(text, word)?;
            let is_inside = is_latin(word[0]) && part(text, 0, from).ends_with(is_latin);
            (!is_inside).then_some((at, from))
        })
    }

    /// How many bytes at the end of `text` may be the beginning of a token.
    pub(super) fn begun(&self, text: &str) -> usize {
        let seen = text.trim_end_matches(is_unseen_sign);
        let bare = seen.strip_suffix(is_blank).unwrap_or(seen);
        if let Some((_, from)) = self.ending(bare) {
            // A longer word may have begun before it.
            return self.begun_word(bare).max(bare.len() - from) + text.len() - bare.len();
        }
        match self.begun_word(seen) {
            0 => 0,
            begun => begun + text.len() - seen.len(),
        }
    }

    /// The same for the letters of a word alone.
    fn begun_word(&self, text: &str) -> usize {
        let begun = self.all.iter().filter_map(|word| {
            let most = word.len().min(text.chars().count());
            (1..=most).rev().find_map(|count| {
                let from = ends(text, &word[..count])?;
                let is_inside = is_latin(word[0]) && part(text, 0, from).ends_with(is_latin);
                (!is_inside).then_some(text.len() - from)
            })
        });
        begun.max().unwrap_or_default()
    }
}

/// The next digits of `text` from `from` on.
pub(super) fn digits(text: &str, from: usize) -> Option<Range<usize>> {
    let rest = part(text, from, text.len());
    let begin = rest.find(is_digit)?;
    let behind = part(rest, begin, rest.len()).trim_start_matches(is_digit);
    Some(from + begin..text.len() - behind.len())
}

/// The bytes `from..to` of `text`. A wrong place gives nothing, where it would else be told with the text.
pub(super) fn part(text: &str, from: usize, to: usize) -> &str {
    text.get(from..to).unwrap_or_default()
}

/// Where `word` begins when `text` ends with it.
fn ends(text: &str, word: &[char]) -> Option<usize> {
    let mut letters = text.char_indices().rev();
    let mut from = text.len();
    for c in word.iter().rev() {
        let (at, letter) = letters.next()?;
        if same(letter) != *c {
            return None;
        }
        from = at;
    }
    Some(from)
}

/// The number that `digits` are in a token, which never begins with a nought.
fn number(digits: &str) -> Option<u32> {
    let mut number = 0_u32;
    for digit in digits.chars() {
        let digit = narrow(digit).to_digit(10)?;
        if number == 0 && digit == 0 {
            return None;
        }
        number = number.checked_mul(10)?.checked_add(digit)?;
    }
    Some(number)
}

/// A letter as it is compared. A service may write a word in capitals.
fn same(c: char) -> char {
    narrow(c).to_ascii_lowercase()
}

/// A letter of a script whose words are parted by spaces.
fn is_latin(c: char) -> bool {
    !is_syllable(c) && c.is_alphabetic()
}

/// A line end and a tab take no room either, but they part what is beside them.
fn is_unseen_sign(c: char) -> bool {
    is_unseen(c) && !c.is_whitespace()
}

fn is_digit(c: char) -> bool {
    narrow(c).is_ascii_digit()
}

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\u{A0}' | '\u{3000}')
}
