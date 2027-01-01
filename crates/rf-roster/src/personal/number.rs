//! Mails, and the numbers of cards, licences, passports and accounts.

use std::sync::LazyLock;

use super::digits::{Digits, Join, groups, is_whole, join, pair, value};
use super::{Found, Grade, Kind, Look};
use crate::fold::Gap;
use crate::near::{Label, Near, is_price};
use crate::words::words;

const OFFICE: &str = include_str!("../words/office.txt");

/// The longest that is before the `@`, and behind it.
const LONGEST_USER: usize = 64;
const LONGEST_DOMAIN: usize = 255;
/// How far from an account the name of a bank may be.
const BANK: usize = 15;
/// The most groups that the account of any bank has.
const MOST_GROUPS: usize = 4;

/// How the domains of offices end.
static OFFICES: LazyLock<Vec<&str>> = LazyLock::new(|| words(OFFICE, "mail").collect());

/// All mails of a text.
pub(super) fn mails(near: &Near) -> Vec<Found> {
    let letters = near.letters();
    let signs = letters
        .iter()
        .enumerate()
        .filter(|(_, letter)| letter.c == '@');
    signs.filter_map(|(at, _)| mail(near, at)).collect()
}

/// The mail around the sign at `sign`. A form leaves blanks around it, and a long one breaks there.
fn mail(near: &Near, sign: usize) -> Option<Found> {
    let letters = near.letters();
    let is_user = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
    let mut from = sign;
    while from > 0 && sign - from < LONGEST_USER && is_user(letters[from - 1].c) {
        let most = if from == sign { Gap::Line } else { Gap::Unseen };
        if letters[from].gap > most {
            break;
        }
        from -= 1;
    }
    while from < sign && !letters[from].c.is_ascii_alphanumeric() {
        from += 1;
    }
    let mut to = sign + 1;
    // Where the last name of the domain begins, and how many dots are before it.
    let (mut last, mut dots) = (to, 0);
    while let Some(letter) = letters.get(to).filter(|_| to - sign < LONGEST_DOMAIN) {
        // The line may end behind the first dot. Behind a later one the sentence does.
        let is_break = to == sign + 1 || (to == last && dots == 1);
        if letter.gap > if is_break { Gap::Line } else { Gap::Unseen } {
            break;
        }
        match letter.c {
            '.' if to > last => (last, dots) = (to + 1, dots + 1),
            c if c.is_ascii_alphanumeric() || c == '-' => {}
            _ => break,
        }
        to += 1;
    }
    // `example.com.` and `example.com-`: the sign is of the sentence.
    while to > last && letters[to - 1].c == '-' {
        to -= 1;
    }
    if to == last && dots > 1 {
        to -= 1;
        dots -= 1;
        last = (sign + 1..to).rev().find(|at| letters[*at].c == '.')? + 1;
    }
    // Digits that are joined to the end are of something else.
    let country = letters[last..to]
        .iter()
        .take_while(|letter| letter.c.is_ascii_alphabetic());
    let country = country.count();
    if from == sign || dots == 0 || !(2..=24).contains(&country) {
        return None;
    }
    let to = last + country;
    let domain: String = letters[sign + 1..to]
        .iter()
        .map(|letter| letter.c)
        .collect();
    let is_office = OFFICES.iter().any(|office| {
        let rest = domain.strip_suffix(office);
        rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    });
    Some(Found {
        from,
        to,
        kind: Kind::Email,
        grade: if is_office {
            Grade::Office
        } else {
            Grade::Sure
        },
    })
}

/// Four groups of four, or fifteen digits of the one company that has them, with a sum that is right.
pub(super) fn card(look: &Look<'_>, at: usize) -> Option<Found> {
    let near = &look.near;
    let run = *near.runs.get(at)?;
    let (count, to, join) = match run.len() {
        16 | 15 => (1, run.to, None),
        4 => {
            let four = groups(near, at, &[4; 4]).map(|(to, join)| (4, to, Some(join)));
            four.or_else(|| groups(near, at, &[4, 6, 5]).map(|(to, join)| (3, to, Some(join))))?
        }
        _ => return None,
    };
    if !matches!(join, None | Some(Join::Dash | Join::Space | Join::Dot)) {
        return None;
    }
    // A row of numbers that goes on is no card.
    let is_same = |one: usize, next: usize| {
        let is_four = near.runs.get(one).is_some_and(|run| run.len() == 4);
        join.is_some() && is_four && self::join(near, next) == join
    };
    let goes_on = is_same(at + count, at + count - 1)
        || at
            .checked_sub(1)
            .is_some_and(|before| is_same(before, before));
    let digits = Digits::of(near, at, count)?;
    let digits = digits.as_bytes();
    let is_brand = match digits {
        [b'3', b'4' | b'7', ..] => digits.len() == 15,
        [b'2'..=b'6' | b'9', ..] => digits.len() == 16,
        _ => false,
    };
    // `2023 2024 2025 2026`
    let are_years = || {
        digits
            .chunks(4)
            .all(|four| (1900..2100).contains(&value(four)))
    };
    if !is_brand
        || goes_on
        || !has_sum(digits)
        || are_years()
        || !is_whole(near, run.from, to, join == Some(Join::Dot))
    {
        return None;
    }
    let is_sure = join == Some(Join::Dash) || near.labels(run.from, to).has(Label::Card);
    Some(Found {
        from: run.from,
        to,
        kind: Kind::Card,
        grade: if is_sure { Grade::Sure } else { Grade::Ask },
    })
}

/// Whether the last digit is the one that the others ask for: every other one counts twice.
fn has_sum(digits: &[u8]) -> bool {
    let twice = [1, 2].into_iter().cycle();
    let digits = digits.iter().rev().map(|digit| u32::from(digit - b'0'));
    let sum: u32 = digits
        .zip(twice)
        .map(|(digit, times)| digit * times)
        .map(|digit| digit / 10 + digit % 10)
        .sum();
    sum.is_multiple_of(10)
}

/// The number of a driving licence. The older ones have the name of the region in place of its number.
pub(super) fn licence(look: &Look<'_>, at: usize) -> Option<Found> {
    let near = &look.near;
    let run = *near.runs.get(at)?;

    let (to, join, has_region) = match run.len() {
        12 => (run.to, None, true),
        10 => (run.to, None, false),
        2 => {
            let long = groups(near, at, &[2, 2, 6, 2]);
            let (to, join) = long.or_else(|| groups(near, at, &[2, 6, 2]))?;
            (to, Some(join), long.is_some())
        }
        _ => return None,
    };
    let is_labelled = near.labels(run.from, to).has(Label::Licence);
    let is_form = join == Some(Join::Dash) && has_region;
    let region = || Digits::of(near, at, 1).map(|digits| pair(&digits.as_bytes()[..2]));
    if !(is_labelled || is_form)
        || matches!(join, Some(Join::Cell | Join::Line))
        || (has_region && !matches!(region()?, 11..=26 | 28))
        || !is_whole(near, run.from, to, join == Some(Join::Dot))
    {
        return None;
    }
    Some(Found {
        from: run.from,
        to,
        kind: Kind::Licence,
        grade: if is_labelled { Grade::Sure } else { Grade::Ask },
    })
}

/// The number of a passport, which many a product has too. So it needs its word.
pub(super) fn passport(look: &Look<'_>, at: usize) -> Option<Found> {
    let near = &look.near;
    let letters = near.letters();
    let run = *near.runs.get(at)?;
    let from = run.from.checked_sub(1)?;
    let is_near = |at: usize| {
        letters
            .get(at)
            .is_some_and(|letter| letter.gap <= Gap::Space)
    };
    if !matches!(letters[from].c, 'm' | 's' | 'r' | 'o' | 'd' | 'g') || !is_near(run.from) {
        return None;
    }
    let to = match run.len() {
        8 => run.to,
        3 => {
            let next = near.runs.get(at + 1)?;
            let is_letter = next.from == run.to + 1 && letters[run.to].c.is_ascii_alphabetic();
            let is_joined = is_near(run.to) && is_near(next.from);
            (is_letter && is_joined && next.len() == 4).then_some(next.to)?
        }
        _ => return None,
    };
    let is_one = is_whole(near, from, to, false) && near.labels(from, to).has(Label::Passport);
    is_one.then_some(Found {
        from,
        to,
        kind: Kind::Passport,
        grade: Grade::Sure,
    })
}

/// The number of an account. Each bank has its own form, so the words near it are all there is.
pub(super) fn account(look: &Look<'_>, at: usize) -> Option<Found> {
    let near = &look.near;
    let from = near.runs.get(at)?.from;
    let (to, join) = groups_of_account(near, at)?;
    let labels = near.labels(from, to);
    let is_labelled = labels.has(Label::Account) || near.has_behind(to, Label::Account, BANK);
    // What something is paid with is an account only when it does not look like a price.
    let is_paid = || join == Some(Join::Dash) && is_beside(near, (from, to), Label::Pay);
    let is_bank = || {
        let is_price = join.is_none() && is_price(near, to);
        join != Some(Join::Space) && !is_price && is_beside(near, (from, to), Label::Bank)
    };
    let is_other = || {
        let others = [Label::Company, Label::Phone].into_iter();
        let mut others = others.filter(|label| labels.has(*label));
        others.any(|label| !near.is_of_another(from, to, label))
    };
    if !is_labelled && ((!is_bank() && !is_paid()) || is_other()) {
        return None;
    }
    let is_sure = is_labelled && join != Some(Join::Space);
    Some(Found {
        from,
        to,
        kind: Kind::Account,
        grade: if is_sure { Grade::Sure } else { Grade::Ask },
    })
}

/// Where the groups from `at` on end that have the form of an account, and what is between them. Another
/// number may stand behind it with no more than a blank between them, so it is the longest one that fits:
/// `3020000000011 2027년`.
fn groups_of_account(near: &Near, at: usize) -> Option<(usize, Option<Join>)> {
    let from = near.runs.get(at)?.from;
    let mut lengths = [0; MOST_GROUPS];
    let mut first = None;
    let mut longest = None;
    for count in 1..=MOST_GROUPS {
        let Some(run) = near.runs.get(at + count - 1) else {
            break;
        };
        lengths[count - 1] = run.len();
        if is_account(near, at, &lengths[..count]) && is_whole(near, from, run.to, false) {
            longest = Some((run.to, first));
        }
        let join = join(near, at + count - 1);
        let is_same = match first {
            None => matches!(join, Some(Join::Dash | Join::Space)),
            _ => join == first,
        };
        if !is_same {
            break;
        }
        first = join;
    }
    longest
}

/// Whether the groups from `at` on, which are so long, may be an account.
fn is_account(near: &Near, at: usize, lengths: &[usize]) -> bool {
    let is_form = (10..=14).contains(&lengths.iter().sum::<usize>())
        && (lengths.len() == 1 || lengths.iter().all(|length| (2..=7).contains(length)));
    let is_day = || {
        let year = Digits::of(near, at, 1).map(|digits| value(digits.as_bytes()));
        lengths.starts_with(&[4, 2, 2]) && year.is_some_and(|year| (1900..2100).contains(&year))
    };
    // Three, two and five are the groups of a company.
    is_form && *lengths != [3, 2, 5] && !is_day()
}

/// Whether a word for `label` stands right before or behind a number.
fn is_beside(near: &Near, (from, to): (usize, usize), label: Label) -> bool {
    near.labels(from, to).has(label)
        || near.has_before(from, label, BANK)
        || near.has_behind(to, label, BANK)
}
