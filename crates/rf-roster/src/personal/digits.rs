//! Digits that stand near each other, and what is between them.

use crate::fold::Gap;
use crate::near::Near;

/// What parts two groups of digits of one number.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Join {
    /// With or without blanks around it, or a line end.
    Dash,
    Dot,
    Space,
    /// `031)000`, `031)-000`.
    Close,
    /// `82(0)10`.
    Open,
    Tilde,
    Under,
    Slash,
    /// A line end and nothing else.
    Line,
    Cell,
}

/// What is between the digits `at` and the next ones; `None` when they belong to different things.
pub(super) fn join(near: &Near, at: usize) -> Option<Join> {
    let [one, next] = near.runs.get(at..at + 2)? else {
        return None;
    };
    let between = near.letters().get(one.to..next.from)?;
    let gap = near.folded.widest(one.to - 1, next.from + 1);
    let join = match between {
        [] => match gap {
            Gap::Line => Join::Line,
            Gap::Cell => Join::Cell,
            Gap::Blank => return None,
            _ => Join::Space,
        },
        [sign] => match sign.c {
            // A form has the dash in a cell of its own.
            '-' if gap == Gap::Cell => Join::Cell,
            '-' => Join::Dash,
            '.' | '\u{B7}' => Join::Dot,
            ')' => Join::Close,
            '(' => Join::Open,
            '~' => Join::Tilde,
            '_' => Join::Under,
            '/' => Join::Slash,
            _ => return None,
        },
        [one, next] => match (one.c, next.c) {
            (')', '-' | '.') => Join::Close,
            ('-', '(') => Join::Open,
            ('-', '-') => Join::Dash,
            _ => return None,
        },
        _ => return None,
    };
    // Who breaks a line within a number does so behind a sign.
    let is_near = between.is_empty()
        || gap <= Gap::Space
        || (gap == Gap::Line && join == Join::Dash)
        || join == Join::Cell;
    is_near.then_some(join)
}

/// Where the last of the groups from `at` on ends, when they have these lengths and the same thing is
/// between all of them.
pub(super) fn groups(near: &Near, at: usize, lengths: &[usize]) -> Option<(usize, Join)> {
    let runs = near.runs.get(at..at + lengths.len())?;
    if runs
        .iter()
        .zip(lengths)
        .any(|(run, length)| run.len() != *length)
    {
        return None;
    }
    let first = join(near, at)?;
    let mut others = at + 1..at + lengths.len() - 1;
    others
        .all(|at| join(near, at) == Some(first))
        .then(|| (runs[lengths.len() - 1].to, first))
}

/// The digits of a few groups, one after the other.
#[derive(Clone, Copy, Default)]
pub(super) struct Digits {
    all: [u8; 16],
    len: usize,
}

impl Digits {
    /// The digits of `count` groups from `at` on; `None` for more than any number has.
    pub(super) fn of(near: &Near, at: usize, count: usize) -> Option<Digits> {
        let mut digits = Digits::default();
        for at in at..at + count {
            digits.add(near, at)?;
        }
        Some(digits)
    }

    pub(super) fn of_bytes(digits: &[u8]) -> Option<Digits> {
        let mut all = Digits::default();
        all.all.get_mut(..digits.len())?.copy_from_slice(digits);
        all.len = digits.len();
        Some(all)
    }

    /// Adds the digits of the group `at`; `None`, and some of them may be there, when they are too many.
    pub(super) fn add(&mut self, near: &Near, at: usize) -> Option<()> {
        let run = near.runs.get(at)?;
        for letter in &near.letters()[run.from..run.to] {
            *self.all.get_mut(self.len)? = u8::try_from(letter.c).ok()?;
            self.len += 1;
        }
        Some(())
    }

    /// The same with `digit` before them.
    pub(super) fn behind(&self, digit: u8) -> Option<Digits> {
        let mut digits = Digits::default();
        for digit in std::iter::once(&digit).chain(self.as_bytes()) {
            *digits.all.get_mut(digits.len)? = *digit;
            digits.len += 1;
        }
        Some(digits)
    }

    pub(super) fn as_bytes(&self) -> &[u8] {
        &self.all[..self.len]
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }
}

/// The number that `digits` are.
pub(super) fn value(digits: &[u8]) -> u16 {
    let digits = digits.iter().map(|digit| u16::from(digit - b'0'));
    digits.fold(0, |value, digit| {
        value.saturating_mul(10).saturating_add(digit)
    })
}

/// The same for two of them.
pub(super) fn pair(digits: &[u8]) -> u8 {
    u8::try_from(value(digits)).unwrap_or(u8::MAX)
}

/// Whether the number at `from..to` is a whole one and no part of a longer one. `is_dotted`: it has dots
/// in it, and could be the middle of a longer row of them. A letter before a dot is no part of it
/// (`T.010.0000.1234`), and neither is one behind a dot (`010.0000.1234.hwp`).
pub(super) fn is_whole(near: &Near, from: usize, to: usize, is_dotted: bool) -> bool {
    let folded = &near.folded;
    let is_part = |sign: char, beyond: Option<char>| {
        beyond.is_some_and(|c| c.is_ascii_digit() || (sign == '-' && c.is_ascii_alphabetic()))
    };
    let is_sign = |c: char| c == '-' || (is_dotted && c == '.');
    let before = match folded.joined_before(from) {
        Some(c) if c.is_ascii_alphanumeric() => near.is_behind_word(from),
        Some(c) if is_sign(c) => {
            !is_part(c, folded.joined_before(from - 1)) || near.is_behind_word(from - 1)
        }
        // `0.01000001234`
        Some('.') => {
            let digits = near.run_before(from - 1).map(|run| near.runs[run]);
            !digits.is_some_and(|run| run.len() == 1 && near.letters()[run.from].c == '0')
        }
        _ => true,
    };
    let behind = match folded.joined_behind(to) {
        Some(c) if c.is_ascii_alphanumeric() => false,
        Some(c) if is_sign(c) => !is_part(c, folded.joined_behind(to + 1)),
        _ => true,
    };
    before && behind
}
