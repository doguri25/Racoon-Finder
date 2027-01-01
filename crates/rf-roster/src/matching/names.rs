//! The names of the pupils, put where they are found fast: every file of a folder is asked about.

use std::collections::HashMap;

use super::marks::MARKS;
use super::seen::{letters, word_length};
use crate::class::Class;
use crate::key::is_syllable;

/// How many signs may stand between two words of a name.
const MOST_BETWEEN: usize = 3;
/// What a letter is that may be any.
const ANY: char = '\0';

/// What a name is besides a name.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Besides {
    Nothing,
    /// An everyday word that a teacher gave a pupil as another name.
    Everyday,
    /// A word or the name of somebody known as well, or too short to say anything. No list has all words,
    /// but what one of them has (`채송화`) is a word.
    Word,
}

/// One way to write the name of a pupil, or of several.
pub(super) struct Name {
    letters: Vec<char>,
    /// Before which of the letters something may stand.
    breaks: Vec<bool>,
    /// The places of the pupils in the list.
    pub(super) owners: Vec<usize>,
    is_hangul: bool,
    pub(super) besides: Besides,
    /// Its family name may be the end of the word before it, and the rest a word: `물놀이바다`.
    pub(super) may_be_joined: bool,
}

impl Name {
    fn new(letters: Vec<char>, breaks: Vec<bool>) -> Name {
        let is_hangul = letters.iter().all(|c| is_syllable(*c));
        let is_short = !is_hangul && letters.len() < 3;
        let besides = if is_short || MARKS.both.contains(letters.as_slice()) {
            Besides::Word
        } else if MARKS.given.contains(letters.as_slice()) {
            Besides::Everyday
        } else if MARKS.is_known(letters.as_slice()) {
            Besides::Word
        } else {
            Besides::Nothing
        };
        let may_be_joined = letters.len() > 2
            && MARKS.given.contains(&letters[1..])
            && !MARKS.firm.contains(&letters[..1]);
        Name {
            besides,
            may_be_joined,
            is_hangul,
            owners: Vec::new(),
            letters,
            breaks,
        }
    }

    pub(super) fn is_word(&self) -> bool {
        self.besides == Besides::Word
    }

    pub(super) fn length(&self) -> usize {
        self.letters.len()
    }

    /// Where the name ends that starts at `from`, and whether it is spread out (`김 하늘`).
    fn at(&self, text: &[char], from: usize) -> Option<(usize, bool)> {
        let mut at = from;
        let mut is_spread = false;
        for (letter, may_break) in self.letters.iter().zip(&self.breaks) {
            let rest = &text[at..];
            let signs = rest.iter().position(|c| c.is_alphanumeric())?;
            if signs > 0 && at > from {
                let is_one_space = rest[..signs] == [' '];
                let may_be_apart = *may_break || self.is_hangul && is_one_space;
                if !may_be_apart || signs > MOST_BETWEEN {
                    return None;
                }
                is_spread |= !may_break;
            }
            at += signs;
            if text[at] != *letter {
                return None;
            }
            at += 1;
        }
        Some((at, is_spread))
    }
}

/// Whether the letters at both ends of a name are no part of a longer word or number. Korean is written
/// with words joined to it, so there only what makes a name of Latin letters or digits is looked at.
fn is_whole(text: &[char], from: usize, to: usize) -> bool {
    let same = |one: char, other: char| {
        one.is_ascii_digit() && other.is_ascii_digit() || is_latin(one) && is_latin(other)
    };
    let before = from.checked_sub(1).map(|at| text[at]);
    let is_joined = before.is_some_and(|c| same(c, text[from]))
        || text.get(to).is_some_and(|c| same(*c, text[to - 1]));
    !is_joined
}

fn is_latin(c: char) -> bool {
    c.is_alphabetic() && !is_syllable(c)
}

/// A name in a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Found {
    pub(super) from: usize,
    pub(super) to: usize,
    /// The place of its [`Name`].
    pub(super) name: usize,
    pub(super) is_spread: bool,
    /// Another name of the same length shares letters with it: one of the two is not there.
    pub(super) is_torn: bool,
}

impl Found {
    fn overlaps(&self, other: &Found) -> bool {
        self.from < other.to && other.from < self.to
    }
}

/// A pupil by a part of the name, and where that stands.
pub(super) struct Part {
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) owners: Vec<usize>,
}

pub(super) struct Names {
    all: Vec<Name>,
    by_start: HashMap<[char; 2], Vec<usize>>,
    /// Names of three syllables and more with each of their letters in turn as [`ANY`].
    near: HashMap<Vec<char>, Vec<usize>>,
    near_lengths: Vec<usize>,
    /// What is left of a name without the family name, and the words of a name from abroad.
    given: HashMap<Vec<char>, Vec<usize>>,
    longest_given: usize,
    /// How the names start that are longer: a service may have cut them there.
    starts: HashMap<Vec<char>, Vec<usize>>,
}

impl Names {
    /// The names of `classes`. A pupil is the place among all of them, in their order.
    pub(super) fn new(classes: &[&Class]) -> Names {
        let mut names = Names {
            all: Vec::new(),
            by_start: HashMap::new(),
            near: HashMap::new(),
            near_lengths: Vec::new(),
            given: HashMap::new(),
            longest_given: 0,
            starts: HashMap::new(),
        };
        let mut places: HashMap<Vec<char>, usize> = HashMap::new();
        let pupils = classes.iter().flat_map(|class| &class.pupils).enumerate();
        for (owner, pupil) in pupils {
            for written in std::iter::once(&pupil.name).chain(&pupil.also) {
                let (letters, breaks) = letters(written);
                if letters.len() < 2 || letters.iter().all(char::is_ascii_digit) {
                    continue;
                }
                // Who has left still has a name, which is nobody else's. But nobody asks for them.
                if !pupil.left {
                    names.add_parts(owner, &letters, &breaks);
                }
                let place = *places.entry(letters.clone()).or_insert_with(|| {
                    let start = [letters[0], letters[1]];
                    let place = names.all.len();
                    names.by_start.entry(start).or_default().push(place);
                    names.all.push(Name::new(letters, breaks));
                    place
                });
                put(&mut names.all[place].owners, owner);
            }
        }
        names
    }

    /// Puts in what may be read of a name that is not there as a whole.
    fn add_parts(&mut self, owner: usize, letters: &[char], breaks: &[bool]) {
        let is_hangul = letters.iter().all(|c| is_syllable(*c));
        for length in 2..letters.len() {
            put(
                self.starts.entry(letters[..length].to_vec()).or_default(),
                owner,
            );
        }
        if is_hangul && letters.len() > 2 {
            for at in 0..letters.len() {
                let mut near = letters.to_vec();
                near[at] = ANY;
                put(self.near.entry(near).or_default(), owner);
            }
            put(&mut self.near_lengths, letters.len());
        }
        let mut given: Vec<&[char]> = Vec::new();
        let words: Vec<usize> = (0..letters.len())
            .filter(|at| *at == 0 || breaks[*at])
            .collect();
        if words.len() > 1 {
            let ends = words[1..].iter().copied().chain([letters.len()]);
            given.extend(words.iter().zip(ends).map(|(from, to)| &letters[*from..to]));
        } else if is_hangul {
            given.push(&letters[1..]);
            if letters.len() > 3 {
                given.push(&letters[2..]);
            }
        }
        for part in given {
            let least = if part.iter().all(|c| is_syllable(*c)) {
                2
            } else {
                3
            };
            if part.len() >= least {
                self.longest_given = self.longest_given.max(part.len());
                put(self.given.entry(part.to_vec()).or_default(), owner);
            }
        }
    }

    pub(super) fn get(&self, found: &Found) -> &Name {
        &self.all[found.name]
    }

    /// The names in `text` in their order. Where two share letters the longer one is there, and where one is
    /// a part of a longer word there is none.
    pub(super) fn find(&self, text: &[char]) -> Vec<Found> {
        let mut all: Vec<Found> = Vec::new();
        for (from, first) in text.iter().enumerate() {
            let next = text[from + 1..].iter().find(|c| c.is_alphanumeric());
            let Some(places) = next.and_then(|next| self.by_start.get(&[*first, *next])) else {
                continue;
            };
            all.extend(places.iter().filter_map(|place| {
                let name = &self.all[*place];
                let (to, is_spread) = name.at(text, from)?;
                is_whole(text, from, to).then_some(Found {
                    from,
                    to,
                    name: *place,
                    is_spread,
                    is_torn: false,
                })
            }));
        }
        if all.is_empty() {
            return all;
        }
        let length = |found: &Found| self.get(found).length();
        all.sort_by_key(|found| {
            (
                found.is_spread,
                std::cmp::Reverse(length(found)),
                found.from,
            )
        });
        let mut kept: Vec<Found> = Vec::new();
        for mut found in all {
            let is_equal = |other: &Found| {
                length(other) == length(&found) && other.is_spread == found.is_spread
            };
            let sharing = kept.iter().filter(|other| other.overlaps(&found));
            if !sharing.clone().all(is_equal) {
                continue;
            }
            found.is_torn = sharing.count() > 0;
            for other in kept.iter_mut().filter(|other| other.overlaps(&found)) {
                other.is_torn = true;
            }
            kept.push(found);
        }
        kept.retain(|found| !is_hidden(text, found.from, found.to));
        kept.sort_by_key(|found| found.from);
        kept
    }

    /// The pupils whose name has one other letter, where a word starts at `from`.
    pub(super) fn near(&self, text: &[char], from: usize) -> Vec<Part> {
        let word = &text[from..];
        let word = &word[..word_length(word)];
        // `이상한 나라` is about no 이상현.
        let known = MARKS.hiding_at(word).unwrap_or(0);
        let mut parts = Vec::new();
        for length in self.near_lengths.iter().copied() {
            let Some(written) = word.get(..length).filter(|_| known < length) else {
                continue;
            };
            let mut near = written.to_vec();
            let mut owners = Vec::new();
            for at in 0..length {
                let letter = std::mem::replace(&mut near[at], ANY);
                for owner in self.near.get(&near).into_iter().flatten() {
                    put(&mut owners, *owner);
                }
                near[at] = letter;
            }
            if !owners.is_empty() {
                let to = from + length;
                parts.push(Part { from, to, owners });
            }
        }
        parts
    }

    /// The pupils whose given name starts at `from`, where a word starts.
    pub(super) fn given(&self, text: &[char], from: usize) -> Option<Part> {
        let word = &text[from..];
        let word = &word[..word_length(word)];
        let longest = self.longest_given.min(word.len());
        let (length, owners) = (2..=longest).rev().find_map(|length| {
            let owners = self.given.get(&word[..length])?;
            let is_whole = is_syllable(word[0]) || word.get(length).is_none_or(|c| !is_latin(*c));
            is_whole.then_some((length, owners))
        })?;
        let to = from + length;
        (!is_hidden(text, from, to)).then(|| Part {
            from,
            to,
            owners: owners.clone(),
        })
    }

    /// The pupils with a longer name that starts with `text`.
    pub(super) fn longer(&self, text: &[char]) -> &[usize] {
        self.starts.get(text).map_or(&[], Vec::as_slice)
    }

    /// The letters of a name, as [`Names::longer`] takes them.
    pub(super) fn letters(&self, found: &Found) -> &[char] {
        &self.get(found).letters
    }

    pub(super) fn count(&self) -> usize {
        self.all.len()
    }
}

/// Whether a longer word holds what stands from `from` to `to`: `이수` in `이수증`.
fn is_hidden(text: &[char], from: usize, to: usize) -> bool {
    /// Longer than any of the words.
    const FAR: usize = 12;
    (from.saturating_sub(FAR)..=from).any(|at| {
        let end = MARKS.hiding_at(&text[at..]).map_or(0, |length| at + length);
        end >= to && end - at > to - from
    })
}

fn put<T: PartialEq>(list: &mut Vec<T>, one: T) {
    if !list.contains(&one) {
        list.push(one);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matching::marks::word;

    #[test]
    fn a_word_hides_what_is_in_it() {
        let text = word("우리이수증");
        assert!(is_hidden(&text, 2, 4));
        assert!(!is_hidden(&text, 2, 5));
        assert!(!is_hidden(&text, 0, 2));
    }
}
