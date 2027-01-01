//! Birthdays. Every document is full of days, so one is a birthday only where a word says so, or where a
//! column of a class has nothing but days of the right years.

use super::digits::{Digits, is_whole, pair, value};
use super::{Day, Found, Grade, Kind, Look};
use crate::fold::{Gap, Part};
use crate::names::ends_word;
use crate::near::{Label, Labels, Near};
use crate::words::WORDS;

/// How many letters before a day its word may end. In a letter the next day is not far.
const NEAR: usize = 15;
/// How many letters behind a day such a word may begin, and how many may belong to the day: `5일에 출생`.
const BEHIND: usize = 2;
const JOINED: usize = 1;
/// How old the pupils of a class are.
const AGES: std::ops::RangeInclusive<i16> = 5..=20;
/// How many digits a day has that a spreadsheet took for a number.
const NUMBER: usize = 5;
/// Who has a party is older than this.
const YOUNGEST: i16 = 2;

/// A day as it is written.
struct Written {
    to: usize,
    day: Day,
    /// Digits and nothing else.
    is_bare: bool,
}

/// What the digits at `at` are, when they are a birthday or begin one.
pub(super) fn at(look: &Look<'_>, at: usize) -> Option<Found> {
    let near = &look.near;
    let run = *near.runs.get(at)?;
    if run.len() == NUMBER {
        return number(look, at);
    }
    let written = day(look, at)?;
    let to = written.to;
    if !is_whole(near, run.from, to, !written.is_bare) {
        return None;
    }
    let labels = near.labels_within(run.from, to, NEAR);
    let is_born = || {
        let is_old = written.day.year + YOUNGEST <= look.finder.today.year;
        // `… 5일 생일 잔치` is the day of the party, and `… 5일 이후 출생` is said of many.
        let is_apart = !near.has_behind(to, Label::Born, JOINED);
        let is_other = near.has_behind(to, Label::Birthday, BEHIND)
            || (is_apart && near.has_behind(to, Label::Born, BEHIND));
        is_old && is_word_of_birth(labels) && !is_other
    };
    let is_sure = labels.has(Label::Birth) || is_born() || is_called_born(near, to);
    let grade = if is_sure {
        Grade::Sure
    } else if look.is_in(&look.columns.births, run.from) {
        Grade::Ask
    } else {
        return None;
    };
    Some(Found {
        from: run.from,
        to,
        kind: Kind::Birth,
        grade,
    })
}

/// Whether the cell `part`, which begins with the digits `at`, is the day on which somebody was born who
/// goes to school now.
pub(super) fn is_of_pupil(look: &Look<'_>, at: usize, part: Part) -> bool {
    day(look, at).is_some_and(|written| {
        let age = look.finder.today.year - written.day.year;
        written.to == part.to && AGES.contains(&age)
    })
}

/// Whether one of the weaker words for a birthday is among `labels`.
fn is_word_of_birth(labels: Labels) -> bool {
    labels.has(Label::Born) || labels.has(Label::Birthday)
}

/// Whether the word for a birthday is joined to the day: `18.3.5.생`.
fn is_called_born(near: &Near, to: usize) -> bool {
    let born = near.folded.begins_with(to, WORDS.born, Gap::Space);
    born.is_some_and(|end| ends_word(near, end))
}

/// The day that begins with the digits `at`, when there is such a day and it is no later than today.
fn day(look: &Look<'_>, at: usize) -> Option<Written> {
    let near = &look.near;
    let run = *near.runs.get(at)?;
    let digits = Digits::of(near, at, 1)?;
    let digits = digits.as_bytes();
    match digits.len() {
        8 | 6 => {
            let (year, rest) = digits.split_at(digits.len() - 4);
            Some(Written {
                to: run.to,
                day: of(look, year, &rest[..2], &rest[2..])?,
                is_bare: true,
            })
        }
        4 | 2 => {
            let [month, last] = near.runs.get(at + 1..at + 3)?.try_into().ok()?;
            let parts: [crate::near::Run; 2] = [month, last];
            if parts.iter().any(|run| run.len() > 2)
                || !is_between(near, run.to, 0, month.from)
                || !is_between(near, month.to, 1, last.from)
            {
                return None;
            }
            let (month, of_month) = (Digits::of(near, at + 1, 1)?, Digits::of(near, at + 2, 1)?);
            let day = of(look, digits, month.as_bytes(), of_month.as_bytes())?;
            let unit = WORDS.day.get(2).copied().unwrap_or_default();
            let end = near.folded.begins_with(last.to, unit, Gap::Space);
            let end = end.or_else(|| near.folded.begins_with(last.to, ".", Gap::Unseen));
            Some(Written {
                to: end.unwrap_or(last.to),
                day,
                is_bare: false,
            })
        }
        _ => None,
    }
}

/// Five digits that are a cell below the word for a birthday. They are six of them whose nought was lost,
/// or the days since 1900, as a spreadsheet keeps a day. Either may be right, and both are a birthday.
fn number(look: &Look<'_>, at: usize) -> Option<Found> {
    let near = &look.near;
    let run = *near.runs.get(at)?;
    let part = near.part(run.from).filter(|part| part.row.is_some())?;
    let labels = near.labels(run.from, run.to);
    let is_cell = (part.from, part.to) == (run.from, run.to);
    (is_cell && (labels.has(Label::Birth) || is_word_of_birth(labels))).then_some(Found {
        from: run.from,
        to: run.to,
        kind: Kind::Birth,
        grade: Grade::Sure,
    })
}

/// Whether what parts a day is between `from` and `to`: a sign, or the word for the part before it.
fn is_between(near: &Near, from: usize, unit: usize, to: usize) -> bool {
    let unit = WORDS.day.get(unit).copied().unwrap_or_default();
    if near.folded.widest(from - 1, to + 1) > Gap::Space {
        return false;
    }
    let is_word = near.folded.begins_with(from, unit, Gap::Space) == Some(to);
    is_word
        || matches!(near.letters()[from..to], [sign] if matches!(sign.c, '-' | '.' | '/' | '\u{B7}'))
}

/// A year of two digits is the latest that was.
fn of(look: &Look<'_>, year: &[u8], month: &[u8], day: &[u8]) -> Option<Day> {
    let today = look.finder.today;
    let (month, day) = (pair(month), pair(day));
    let is_past = |day: &Day| *day <= today;
    if year.len() == 4 {
        let year = value(year);
        return Day::of(year, month, day).filter(|day| year >= 1900 && is_past(day));
    }
    let year = value(year);
    let mut centuries = [2000, 1900].into_iter();
    centuries.find_map(|century| Day::of(century + year, month, day).filter(is_past))
}
