//! The numbers that the state gives to those who live in the country: six digits of the birthday, one for
//! the century and the sex, and six more.

use super::digits::{Digits, Join, is_whole, join, pair};
use super::number::account;
use super::{Day, Found, Grade, Kind, Look};
use crate::fold::Gap;
use crate::near::Label;

/// How many digits the birthday has, and the whole number.
const BORN: usize = 6;
const ALL: usize = 13;
/// What somebody writes in place of a digit that is not to be seen.
const COVERS: [char; 17] = [
    '*', '●', '○', '◯', '◎', '•', '·', 'x', '#', '■', '□', '▪', '∗', '★', '☆', '⁎', '\u{FFFD}',
];
/// The fewest of them.
const COVERED: usize = 5;

/// What the digits at `at` are, when they are the number of a person or begin one.
pub(super) fn at(look: &Look<'_>, at: usize) -> Option<Found> {
    let near = &look.near;
    let run = *near.runs.get(at)?;
    match run.len() {
        BORN => {
            let whole = near
                .runs
                .get(at + 1)
                .filter(|next| next.len() == ALL - BORN);
            let join = whole.and_then(|next| Some((next.to, join(near, at)?)));
            match join {
                Some((to, join)) => {
                    let digits = Digits::of(near, at, 2)?;
                    read(look, (run.from, to), &digits, Some(join))
                }
                None => covered(look, at),
            }
        }
        ALL => {
            let found = read(look, (run.from, run.to), &Digits::of(near, at, 1)?, None)?;
            // Without a word for it, and with a bank beside it, it is more likely an account.
            let is_account = found.grade == Grade::Bare && account(look, at).is_some();
            (!is_account).then_some(found)
        }
        // A spreadsheet drops the noughts of a number that was typed as one.
        10..ALL => {
            let part = near.part(run.from).filter(|part| part.row.is_some())?;
            let is_cell = (part.from, part.to) == (run.from, run.to);
            if !is_cell || !near.labels(run.from, run.to).has(Label::Resident) {
                return None;
            }
            let mut digits = Digits::of(near, at, 1)?;
            while digits.len() < ALL {
                digits = digits.behind(b'0')?;
            }
            read(look, (run.from, run.to), &digits, None)
        }
        _ => None,
    }
}

/// What thirteen `digits` at `from..to` are.
fn read(
    look: &Look<'_>,
    (from, to): (usize, usize),
    digits: &Digits,
    join: Option<Join>,
) -> Option<Found> {
    let near = &look.near;
    let digits = digits.as_bytes();
    let born = born(digits, look.finder.today)?;
    if !is_whole(near, from, to, join == Some(Join::Dot)) {
        return None;
    }
    let is_foreign = matches!(digits[BORN], b'5'..=b'8');
    let labels = near.labels(from, to);
    let is_labelled = labels.has(Label::Resident);
    let is_right = is_right(digits, is_foreign);
    let is_unchecked = born >= look.finder.no_check_since;
    // An account may have the same groups.
    if labels.has(Label::Account) && !is_labelled && !is_right {
        return None;
    }
    let is_dashed = join == Some(Join::Dash);
    let is_company =
        labels.has(Label::Company) && !is_labelled && !near.is_of_another(from, to, Label::Company);
    let grade = if is_company {
        // One of a company is right by chance only.
        if is_dashed && is_right {
            Grade::Ask
        } else {
            Grade::Bare
        }
    } else if is_dashed {
        if is_labelled || is_right || is_unchecked {
            Grade::Sure
        } else {
            Grade::Ask
        }
    } else if is_labelled && (is_right || is_unchecked) {
        Grade::Sure
    } else if is_labelled || (is_right && !(join.is_none() && is_of_goods(digits))) {
        Grade::Ask
    } else if matches!(join, Some(Join::Cell | Join::Line | Join::Dot)) {
        // Two numbers that happen to stand beside each other.
        return None;
    } else if labels.is_empty() && !is_of_goods(digits) && is_beside_pupil(look, from) {
        // A list without heads: the name in the same line is as good as a word.
        Grade::Ask
    } else {
        Grade::Bare
    };
    let kind = if is_foreign {
        Kind::Foreigner
    } else {
        Kind::Resident
    };
    Some(Found {
        from,
        to,
        kind,
        grade,
    })
}

/// Whether a pupil is named in the line, or the row, of the number at `from`.
fn is_beside_pupil(look: &Look<'_>, from: usize) -> bool {
    let line = look.near.line(from);
    look.has_pupil(line.start, line.end)
}

/// A number of which somebody covered the end, or left it out: `991231-3******`, `991231-*******`.
fn covered(look: &Look<'_>, at: usize) -> Option<Found> {
    let near = &look.near;
    let letters = near.letters();
    let run = near.runs[at];
    let is_near = |at: usize| {
        letters
            .get(at)
            .is_some_and(|letter| letter.gap <= Gap::Space)
    };
    let has_dash = is_near(run.to) && letters[run.to].c == '-';
    let begin = run.to + usize::from(has_dash);
    let sex = near.run_at(begin).map(|at| near.runs[at]);
    let sex = sex.filter(|sex| sex.len() == 1 && is_near(begin));
    let covers = sex.map_or(begin, |sex| sex.to);
    let count = (covers..letters.len().min(covers + ALL - BORN + 1))
        .take_while(|at| is_near(*at) && COVERS.contains(&letters[*at].c))
        .count();
    let to = covers + count;
    let mut digits = [b'0'; BORN + 1];
    for (digit, letter) in digits.iter_mut().zip(&letters[run.from..run.to]) {
        *digit = u8::try_from(letter.c).ok()?;
    }
    let is_born = match sex {
        Some(sex) => {
            digits[BORN] = u8::try_from(letters[sex.from].c).ok()?;
            born(&digits, look.finder.today).is_some()
        }
        None => b"13".iter().any(|sex| {
            digits[BORN] = *sex;
            born(&digits, look.finder.today).is_some()
        }),
    };
    // `140305-3` is half of it, and says no less.
    let is_half = || {
        sex.is_some() && has_dash && count == 0 && near.labels(run.from, to).has(Label::Resident)
    };
    let is_one = is_born
        && (count >= COVERED && (has_dash || sex.is_some()) || is_half())
        && is_whole(near, run.from, to, false);
    is_one.then_some(Found {
        from: run.from,
        to,
        kind: Kind::ResidentMasked,
        grade: Grade::Ask,
    })
}

/// The birthday that the first seven `digits` tell, when there is such a day and it is no later than
/// `today`.
fn born(digits: &[u8], today: Day) -> Option<Day> {
    let century = match digits.get(BORN)? {
        b'1' | b'2' | b'5' | b'6' => 1900,
        b'3' | b'4' | b'7' | b'8' => 2000,
        // Who was born before 1900 is not in any list.
        _ => return None,
    };
    let year = century + u16::from(pair(&digits[..2]));
    Day::of(year, pair(&digits[2..4]), pair(&digits[4..6])).filter(|born| *born <= today)
}

/// Whether the last digit is what the others make it. That of foreigners is two more.
fn is_right(digits: &[u8], is_foreign: bool) -> bool {
    let weights = (2..=9).chain(2..=5);
    let sum: u32 = digits
        .iter()
        .zip(weights)
        .map(|(digit, weight)| u32::from(digit - b'0') * weight)
        .sum();
    let check = (11 - sum % 11 + if is_foreign { 2 } else { 0 }) % 10;
    digits
        .last()
        .is_some_and(|last| u32::from(last - b'0') == check)
}

/// Whether the last digit is the one of a bar code on something to buy.
fn is_of_goods(digits: &[u8]) -> bool {
    let weights = [1, 3].into_iter().cycle();
    let sum: u32 = digits
        .iter()
        .zip(weights)
        .map(|(digit, weight)| u32::from(digit - b'0') * weight)
        .sum();
    sum.is_multiple_of(10)
}
