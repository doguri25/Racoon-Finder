//! Names with signs between their letters. A text for the web has marks in the middle of a word
//! (`김**하늘**이`), and a name is written with something between its parts to make it look like a title
//! (`김 · 하 · 늘`), like a file (`Ann_Lee`), or so that no search finds it (`김-하-늘`).
//!
//! Only who hides names looks for them. It is done around each sign, and most signs of a text end a word:
//! nothing goes on behind them, and they cost nothing.

use super::{JOINED, LONGEST_TAIL, Named, Names, Way, Written, is_free, is_within_word, whose};
use crate::fold::{Gap, Letter};
use crate::key::{is_letter_or_number, is_syllable};
use crate::near::Near;

/// The most signs between two letters of a name.
const MOST: usize = 4;

/// What stands between two letters.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Signs {
    Nothing,
    /// They say how the letters look, and part no words.
    Looks,
    /// They part things as well: `이/수/정`.
    Parts,
}

/// The letters around some signs, without them.
struct Bare {
    /// The gap of each is the widest one since the letter before it.
    letters: Vec<Letter>,
    /// The place of each among the letters of the text, and what stands before it.
    places: Vec<(usize, Signs)>,
    /// Which one is the first behind the signs. No sign is between those before it.
    middle: usize,
}

/// The signs from a place of a text on, up to the next letter.
struct Between {
    /// The place of that letter.
    to: usize,
    signs: Signs,
    gap: Gap,
}

impl Between {
    /// What stands between the letter before `from` and the next one. `None` when no name goes on behind it.
    /// `from` is never the first one.
    fn of(letters: &[Letter], from: usize) -> Option<Between> {
        let (mut signs, mut gap) = (Signs::Nothing, Gap::None);
        // Most signs part things when a space is beside them: `이. 수업은`.
        let mut is_tight = false;
        for (to, letter) in (from..).zip(letters.get(from..)?).take(MOST + 1) {
            gap = gap.max(letter.gap);
            if gap > Gap::Space || (is_tight && gap > Gap::Unseen) {
                return None;
            }
            if is_letter_or_number(letter.c) {
                return Some(Between { to, signs, gap });
            }
            let sign = match letter.c {
                '*' | '_' | '~' | '\'' | '\\' => Signs::Looks,
                _ => Signs::Parts,
            };
            signs = signs.max(sign);
            // `NGUYEN, THI HANEUL`, as it is in a passport.
            let is_comma = letter.c == ',' && !is_syllable(letters[from - 1].c);
            is_tight |= sign == Signs::Parts && !is_comma && !matches!(letter.c, '|' | '\u{B7}');
            if is_tight && gap > Gap::Unseen {
                return None;
            }
        }
        None
    }
}

impl Bare {
    /// What is around each of the signs, when a name of up to `longest` letters may go on behind them.
    fn all(near: &Near, longest: usize) -> impl Iterator<Item = Bare> {
        let letters = near.letters();
        let is_between = move |at: &usize| {
            let before = at.checked_sub(1).map(|before| letters[before].c);
            !is_letter_or_number(letters[*at].c) && before.is_some_and(is_letter_or_number)
        };
        (0..letters.len())
            .filter(is_between)
            .filter_map(move |at| Bare::around(letters, at, longest))
    }

    /// The letters around the signs from `sign` on.
    fn around(letters: &[Letter], sign: usize, longest: usize) -> Option<Bare> {
        let mut between = Between::of(letters, sign)?;
        // No name has a sign between two digits, and numbers are full of them.
        if letters[sign - 1].c.is_ascii_digit() && letters[between.to].c.is_ascii_digit() {
            return None;
        }
        let mut from = sign - 1;
        while from > 0
            && sign - from < longest
            && letters[from].gap <= Gap::Space
            && is_letter_or_number(letters[from - 1].c)
        {
            from -= 1;
        }
        let mut bare = Bare {
            letters: letters[from..sign].to_vec(),
            places: (from..sign).map(|at| (at, Signs::Nothing)).collect(),
            middle: sign - from,
        };
        let most = bare.middle + longest + LONGEST_TAIL;
        loop {
            let mut letter = letters[between.to];
            letter.gap = between.gap;
            bare.letters.push(letter);
            bare.places.push((between.to, between.signs));
            if bare.letters.len() > most {
                break;
            }
            let Some(next) = Between::of(letters, between.to + 1) else {
                break;
            };
            between = next;
        }
        Some(bare)
    }

    /// The places of the letters `from..to` in the text, with the signs between them.
    fn place(&self, from: usize, to: usize) -> (usize, usize) {
        (self.places[from].0, self.places[to - 1].0 + 1)
    }

    /// The rest of the word behind the letter before `to`, seen through the signs. `None` when it is too
    /// long.
    fn joined(&self, to: usize) -> Option<String> {
        let rest = self.letters[to..].iter().zip(&self.places[to..]);
        let joined = rest.take_while(|(letter, (_, signs))| {
            letter.gap <= Gap::Unseen && *signs <= Signs::Looks && is_syllable(letter.c)
        });
        let joined: String = joined
            .take(LONGEST_TAIL + 1)
            .map(|(letter, _)| letter.c)
            .collect();
        (joined.chars().count() <= LONGEST_TAIL).then_some(joined)
    }

    /// The name that the letters `from..to` are, which stand on both sides of the signs.
    fn named<'a>(
        &self,
        near: &Near,
        (from, to): (usize, usize),
        written: &'a Written,
    ) -> Option<Named<'a>> {
        let (mut signs, mut is_spaced) = (Signs::Nothing, false);
        for at in from + 1..to {
            let (gap, sign) = (self.letters[at].gap, self.places[at].1);
            let is_parted = gap > Gap::Unseen || sign > Signs::Nothing;
            // In `Ann_Lee` it stands for the space.
            if !is_parted || written.spaces[at - from] {
                continue;
            }
            // `a-nn` is no writing of a name.
            if !is_syllable(self.letters[at].c) && !is_syllable(self.letters[at - 1].c) {
                return None;
            }
            signs = signs.max(sign);
            is_spaced |= gap > Gap::Unseen;
        }
        let joined = self.joined(to);
        let may_follow = joined
            .as_deref()
            .is_some_and(|tail| JOINED.may_follow(tail));
        let tail = joined.and_then(|tail| JOINED.tail(&tail));
        let (from, to) = self.place(from, to);
        if is_within_word(near, from, to) {
            return None;
        }
        let is_free = is_free(near, from);
        let is_word = is_free && tail.is_some();
        // Without the signs it would be found as well, as a part of a longer word.
        let is_looks = signs <= Signs::Looks && !is_spaced;
        let is_long = written.spaces.len() > 2;
        if !(is_free && may_follow || is_looks && (is_free || is_long)) {
            return None;
        }
        let (who, number, has_number) = whose(near, (from, to), written);
        Some(Named {
            from,
            to,
            who,
            number,
            is_sure: is_word && is_looks && (has_number || !written.is_weak),
            is_word,
            way: Way::Marked,
            shown: &written.shown,
        })
    }
}

impl Names {
    /// `all` and the names with signs in them, in the order of their places. What is a part of one of these
    /// is none itself: `김하` in `김하**늘**`.
    pub(super) fn with_marked<'a>(&'a self, near: &Near, all: Vec<Named<'a>>) -> Vec<Named<'a>> {
        let mut marked: Vec<Named<'_>> = Vec::new();
        let mut found = Vec::new();
        let mut done = 0;
        for bare in Bare::all(near, self.longest) {
            let named = (0..bare.middle).find_map(|at| {
                if bare.places[at].0 < done {
                    return None;
                }
                self.whole.at(&bare.letters, at, Gap::Space, &mut found);
                let mut found = found
                    .iter()
                    .rev()
                    .map(|(word, written)| (at + word.len(), written));
                found.find_map(|(to, written)| {
                    let is_over = to > bare.middle;
                    is_over.then(|| bare.named(near, (at, to), written))?
                })
            });
            done = named.as_ref().map_or(done, |named| named.to);
            marked.extend(named);
        }
        if marked.is_empty() {
            return all;
        }
        // None of `all` is over another, and neither is one of `marked`.
        let beside = |from: usize, to: usize, all: &[Named<'_>]| {
            let first = all.partition_point(|one| one.to <= from);
            let behind = all.partition_point(|one| one.from < to);
            first..behind.max(first)
        };
        marked.retain(|one| {
            let over = &all[beside(one.from, one.to, &all)];
            over.iter()
                .all(|other| one.from <= other.from && other.to <= one.to)
        });
        let rest = all
            .into_iter()
            .filter(|one| beside(one.from, one.to, &marked).is_empty());
        let mut all: Vec<_> = rest.collect();
        all.append(&mut marked);
        all.sort_by_key(|named| named.from);
        all
    }

    /// The first names with a sign in them (`하**늘**이`, `하-늘`), or one between them and what shows that
    /// they are names (`**솔**이가`).
    pub(super) fn given_marked<'a>(
        &'a self,
        near: &Near,
        all: &mut Vec<(usize, usize, &'a [u16])>,
    ) {
        let mut found = Vec::new();
        for bare in Bare::all(near, self.longest) {
            for at in 0..bare.middle {
                self.given.at(&bare.letters, at, Gap::Unseen, &mut found);
                let given = found.iter().rev().find(|(word, _)| {
                    let to = at + word.len();
                    let is_marked = match word.len() {
                        1 => to == bare.middle && bare.places[to].1 == Signs::Looks,
                        _ => to > bare.middle,
                    };
                    is_marked
                        && is_free(near, bare.places[at].0)
                        && bare
                            .joined(to)
                            .is_some_and(|tail| JOINED.is_given(word, &tail))
                });
                if let Some((word, numbers)) = given {
                    let (from, to) = bare.place(at, at + word.len());
                    all.push((from, to, numbers));
                }
            }
        }
    }
}
