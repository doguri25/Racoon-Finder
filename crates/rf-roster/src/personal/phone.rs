//! Phones: those that one carries, and those of a house or an office.
//!
//! A spreadsheet takes a number that is all digits for an amount and drops the nought before it, so in a
//! cell a phone has one digit less. Only the head of the column, or the other cells of it, can tell it from
//! a price.

use super::digits::{Digits, Join, is_whole, join, value};
use super::{Day, Found, Grade, Kind, Look};
use crate::fold::{Gap, Letter, Part};
use crate::near::{Label, Labels, Near};

/// The most groups: `+82 (0)10-0000-1234`.
const MOST: usize = 5;
/// The digits of the last group.
const LAST: usize = 4;
/// Numbers that stand in forms and examples.
const NOBODYS: [&[u8]; 2] = [b"01000000000", b"01012345678"];
/// How far before a phone somebody at home may be named.
const HOME: usize = 12;

/// How a number begins.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Begin {
    Nought,
    /// With the number of the country, and mostly without the nought.
    Abroad,
    /// The nought was lost.
    Lost,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum What {
    /// `010`, which all new ones have.
    Mobile,
    /// `011` and the others.
    OldMobile,
    Area,
}

/// A number that has the form of a phone.
struct Shape {
    what: What,
    /// As one dials it within the country.
    digits: Digits,
    to: usize,
    joins: [Option<Join>; MOST],
}

impl Shape {
    fn has(&self, join: Join) -> bool {
        self.joins.contains(&Some(join))
    }

    fn is_bare(&self) -> bool {
        self.joins.iter().all(Option::is_none)
    }

    /// Whether a sign is between its groups, and not only blanks.
    fn is_signed(&self) -> bool {
        let signs = [
            Join::Dash,
            Join::Dot,
            Join::Close,
            Join::Tilde,
            Join::Under,
            Join::Slash,
        ];
        signs.into_iter().any(|sign| self.has(sign))
    }

    /// `02-2026-0305`: the number of a letter that has a day in it.
    fn is_day(&self) -> bool {
        let digits = self.digits.as_bytes();
        digits.len() > 8 && is_day(&digits[digits.len() - 8..])
    }
}

/// What the digits at `at` are, when they are a phone or begin one.
pub(super) fn at(look: &Look<'_>, at: usize) -> Option<Found> {
    let near = &look.near;
    let letters = near.letters();
    let run = *near.runs.get(at)?;
    let has_sign = |sign: char| {
        let before = run.from.checked_sub(1).map(|before| letters[before].c);
        before == Some(sign) && letters[run.from].gap <= Gap::Space
    };
    let begin = match letters[run.from].c {
        '0' => Begin::Nought,
        '8' => Begin::Abroad,
        '1'..='7' => return lost(look, at),
        _ => return None,
    };
    let shape = shape(near, at, begin)?;
    if !is_whole(near, run.from, shape.to, shape.has(Join::Dot)) {
        return None;
    }
    let is_told = || {
        has_sign('+')
            || is_phone(near.labels(run.from, shape.to))
            || near.has_before(run.from, Label::Home, HOME)
    };
    if begin == Begin::Abroad && !is_told() {
        return without_plus(near, run.from, &shape);
    }
    let grade = match shape.what {
        What::Area => grade_of_area(look, run.from, &shape)?,
        _ => grade_of_mobile(near, run.from, &shape)?,
    };
    let has_front = match begin {
        Begin::Abroad => has_sign('+'),
        _ => shape.has(Join::Close) && has_sign('('),
    };
    Some(Found {
        from: run.from - usize::from(has_front),
        to: shape.to,
        kind: shape.what.kind(),
        grade,
    })
}

/// A mobile that begins with the number of the country, where neither a plus nor a word says so: somebody
/// left the plus out, or a spreadsheet did.
fn without_plus(near: &Near, from: usize, shape: &Shape) -> Option<Found> {
    let labels = near.labels(from, shape.to);
    let others = [Label::Company, Label::Account, Label::Card];
    let is_other = !shape.is_signed() && others.into_iter().any(|label| labels.has(label));
    if shape.what != What::Mobile || is_other {
        return None;
    }
    let grade = if NOBODYS.contains(&shape.digits.as_bytes()) {
        Grade::Bare
    } else if shape.is_signed() {
        Grade::Sure
    } else {
        Grade::Ask
    };
    Some(Found {
        from,
        to: shape.to,
        kind: Kind::Mobile,
        grade,
    })
}

impl What {
    fn kind(self) -> Kind {
        match self {
            What::Area => Kind::Phone,
            _ => Kind::Mobile,
        }
    }
}

fn is_phone(labels: Labels) -> bool {
    labels.has(Label::Phone) || (labels.has(Label::Home) && !labels.has(Label::Name))
}

fn grade_of_mobile(near: &Near, from: usize, shape: &Shape) -> Option<Grade> {
    let labels = near.labels(from, shape.to);
    let is_labelled = is_phone(labels);
    if NOBODYS.contains(&shape.digits.as_bytes()) {
        return Some(Grade::Bare);
    }
    if shape.has(Join::Cell) {
        // Three cells of a form, one for each group.
        let is_all = shape
            .joins
            .iter()
            .flatten()
            .filter(|join| **join == Join::Cell)
            .count()
            == 2;
        let grade = if is_labelled { Grade::Sure } else { Grade::Ask };
        return (shape.what == What::Mobile && is_all).then_some(grade);
    }
    let is_other =
        labels.has(Label::Company) || labels.has(Label::Account) || labels.has(Label::Card);
    let is_sure = is_labelled
        || shape.is_signed()
        || (shape.what == What::Mobile && !shape.has(Join::Line) && !is_other);
    Some(if is_sure { Grade::Sure } else { Grade::Ask })
}

fn grade_of_area(look: &Look<'_>, from: usize, shape: &Shape) -> Option<Grade> {
    let near = &look.near;
    let labels = near.labels(from, shape.to);
    let is_labelled =
        is_phone(labels) || shape.has(Join::Close) || near.has_before(from, Label::Home, HOME);
    let is_account = labels.has(Label::Account) && !is_labelled;
    let is_apart = shape.has(Join::Cell) || (shape.has(Join::Line) && !is_labelled);
    if is_account || is_apart || (shape.is_day() && !is_labelled) {
        return None;
    }
    Some(if is_office(look, from, shape.to) {
        Grade::Office
    } else if is_labelled {
        Grade::Sure
    } else if shape.is_bare() {
        Grade::Bare
    } else {
        Grade::Ask
    })
}

fn is_office(look: &Look<'_>, from: usize, to: usize) -> bool {
    let is_pupil = |from: usize, to: usize| look.has_pupil(from, to);
    look.near.is_office((from, to), Label::Office, &is_pupil)
}

/// A phone whose nought was lost.
fn lost(look: &Look<'_>, at: usize) -> Option<Found> {
    let near = &look.near;
    let from = near.runs.get(at)?.from;
    let shape = shape(near, at, Begin::Lost)?;
    if shape.has(Join::Cell) || !is_whole(near, from, shape.to, shape.has(Join::Dot)) {
        return None;
    }
    let part = near.part(from)?;
    let is_labelled = is_phone(near.labels(from, shape.to));
    let is_cell = part.row.is_some() && (part.from, part.to) == (from, shape.to);
    let grade = if is_cell && is_labelled {
        if shape.what == What::Area && is_office(look, from, shape.to) {
            Grade::Office
        } else {
            Grade::Sure
        }
    } else if (is_cell && look.is_in(&look.columns.phones, from))
        || (is_labelled && shape.what == What::Mobile)
    {
        Grade::Ask
    } else {
        return None;
    };
    Some(Found {
        from,
        to: shape.to,
        kind: shape.what.kind(),
        grade,
    })
}

/// Whether the cell `part`, which begins with the digits `at`, is a phone without its nought, or a mobile
/// without its plus, and nothing else.
pub(super) fn is_lost_cell(near: &Near, at: usize, part: Part) -> bool {
    let abroad = || shape(near, at, Begin::Abroad).filter(|shape| shape.what == What::Mobile);
    let Some(shape) = shape(near, at, Begin::Lost).or_else(abroad) else {
        return false;
    };
    // `20260132` is the number of a pupil.
    let is_year = || {
        let digits = &shape.digits.as_bytes()[1..];
        digits.len() == 8 && (1900..2100).contains(&value(&digits[..4]))
    };
    shape.to == part.to && !shape.has(Join::Cell) && !(shape.is_bare() && is_year())
}

/// Takes as many groups from `at` on as make a phone.
fn shape(near: &Near, at: usize, begin: Begin) -> Option<Shape> {
    let mut digits = Digits::default();
    // After how many digits a group ends, and what comes then.
    let mut cuts = [(0, Join::Space); MOST];
    let mut shape = None;
    for count in 0..MOST {
        if digits.add(near, at + count).is_none() {
            break;
        }
        if let Some((what, national)) = fit(&digits, &cuts[..count], begin) {
            let mut joins = [None; MOST];
            for (join, (_, cut)) in joins.iter_mut().zip(&cuts[..count]) {
                *join = Some(*cut);
            }
            shape = Some(Shape {
                what,
                digits: national,
                to: near.runs[at + count].to,
                joins,
            });
        }
        let Some(join) = join(near, at + count) else {
            break;
        };
        cuts[count] = (digits.len(), join);
    }
    shape
}

/// What `digits` are, which are parted at `cuts`, and how one dials them within the country.
fn fit(digits: &Digits, cuts: &[(usize, Join)], begin: Begin) -> Option<(What, Digits)> {
    let written = digits.as_bytes();
    // How many of them stand for the nought.
    let front = match begin {
        Begin::Nought => 1,
        Begin::Lost => 0,
        Begin::Abroad => {
            if !written.starts_with(b"82") {
                return None;
            }
            2 + usize::from(written.get(2) == Some(&b'0'))
        }
    };
    let national = Digits::of_bytes(written.get(front..)?)?.behind(b'0')?;
    let (what, prefixes) = what(national.as_bytes())?;
    let last = national.len() - LAST;
    let is_fit = cuts.iter().all(|(cut, join)| {
        if *cut <= front && begin == Begin::Abroad {
            return true;
        }
        let cut = cut + 1 - front;
        let is_prefix = prefixes.contains(&cut) && *join != Join::Open;
        is_prefix || (cut == last && !matches!(join, Join::Open | Join::Close))
    });
    is_fit.then_some((what, national))
}

/// What a number is that one dials like this, and after how many digits its first group may end.
fn what(digits: &[u8]) -> Option<(What, std::ops::RangeInclusive<usize>)> {
    let len = digits.len();
    match digits {
        [b'0', b'1', b'0', ..] if len == 11 => Some((What::Mobile, 3..=3)),
        [b'0', b'1', b'1' | b'6'..=b'9', ..] if matches!(len, 10 | 11) => {
            Some((What::OldMobile, 3..=3))
        }
        [b'0', b'2', ..] if matches!(len, 9 | 10) => Some((What::Area, 2..=2)),
        [b'0', b'3', b'1'..=b'3', ..]
        | [b'0', b'4' | b'6', b'1'..=b'4', ..]
        | [b'0', b'5', b'1'..=b'5', ..]
        | [b'0', b'7', b'0', ..]
            if matches!(len, 10 | 11) =>
        {
            Some((What::Area, 3..=3))
        }
        [b'0', b'5', b'0', ..] if matches!(len, 10..=12) => Some((What::Area, 3..=4)),
        _ => None,
    }
}

/// Whether eight digits are a day of this century or the last.
fn is_day(digits: &[u8]) -> bool {
    let pair = |from: usize| super::digits::pair(&digits[from..from + 2]);
    let year = value(&digits[..4]);
    (1900..2100).contains(&year) && Day::of(year, pair(4), pair(6)).is_some()
}

/// The digits of a phone as one dials it within the country, whatever it was written like. Nothing when
/// `letters` are no phone.
pub(super) fn national(letters: &[Letter]) -> String {
    if letters
        .iter()
        .any(|letter| letter.c.is_alphabetic() || letter.c == '@')
    {
        return String::new();
    }
    let digits = letters
        .iter()
        .map(|letter| letter.c)
        .filter(char::is_ascii_digit);
    let digits: String = digits.collect();
    let abroad = digits
        .strip_prefix("82")
        .filter(|rest| rest.len() > LAST * 2);
    let rest = abroad.unwrap_or(&digits);
    let rest = rest.strip_prefix('0').unwrap_or(rest);
    if rest.is_empty() {
        String::new()
    } else {
        format!("0{rest}")
    }
}
