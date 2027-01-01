//! Addresses: a road or a lot with its number, and all cells below the word for an address.
//!
//! Roads end like many other words (`새로`, `앞으로`), so a number behind one is an address only with the
//! name of a town before it, or with a word that says so. Behind a lot one may stand that does: `번지`.

use std::sync::LazyLock;

use super::digits::{Join, join};
use super::{Found, Grade, Kind, Look};
use crate::fold::{Gap, Letter, Part};
use crate::key::{is_letter_or_number, is_syllable};
use crate::names::ends_word;
use crate::near::{BEFORE, Label, Near, is_post};
use crate::words::{WORDS, words};

const ADDRESS: &str = include_str!("../words/address.txt");

/// The fewest letters that are compared with an address of the school: a part of one would be in many.
pub(super) const SHORTEST: usize = 7;
/// The most digits of a house, a lot or a flat.
const NUMBER: usize = 4;
/// The longest name of a road or a place, and the most of them before the number.
const LONGEST: usize = 16;
const PLACES: usize = 6;
/// The shortest road: two syllables that end like one are mostly another word (`새로`).
const ROAD: usize = 3;
/// How far behind the number of the house the flat may be: the name of the building is between them.
const FLAT: usize = 14;
/// A house has a building, a floor and a flat.
const FLATS: usize = 4;
/// The longest remark in brackets behind an address: `(마바동, 가나아파트)`.
const REMARK: usize = 20;
/// The number of a post district.
const POST: usize = 5;

static ENDS: LazyLock<Ends> = LazyLock::new(|| {
    let of = |section| words(ADDRESS, section).collect();
    Ends {
        place: of("place"),
        no_place: of("no-place"),
        more: of("more"),
        lot: of("lot"),
        under: of("under"),
        branch: of("branch"),
        lot_behind: of("lot-behind"),
        behind: of("behind"),
        no_road: of("no-road"),
        floor: of("floor"),
    }
});

/// The sections of `address.txt`.
struct Ends {
    place: Vec<&'static str>,
    no_place: Vec<&'static str>,
    more: Vec<&'static str>,
    lot: Vec<&'static str>,
    under: Vec<&'static str>,
    branch: Vec<&'static str>,
    lot_behind: Vec<&'static str>,
    behind: Vec<&'static str>,
    no_road: Vec<&'static str>,
    floor: Vec<&'static str>,
}

/// The names before a number.
struct Front {
    from: usize,
    /// The name of a town is among them.
    has_place: bool,
    is_road: bool,
}

/// What the digits at `at` are, when they are the number of a house.
pub(super) fn at(look: &Look<'_>, at: usize) -> Option<Found> {
    let near = &look.near;
    let run = *near.runs.get(at)?;
    let part = near.part(run.from)?;
    if run.len() > NUMBER || is_cell(near, part) {
        return None;
    }
    let Some(front) = front(near, run.from) else {
        return named_flat(look, at);
    };
    if behind(near, run.to, &ENDS.branch).is_some() {
        return None;
    }
    let next = near.runs.get(at + 1).filter(|next| next.len() <= NUMBER);
    let second = next.filter(|_| join(near, at) == Some(Join::Dash));
    let end = second.map_or(run.to, |second| second.to);
    let lot = behind(near, end, &ENDS.lot_behind);
    let (to, has_flat) = flats(
        near,
        at + 1 + usize::from(second.is_some()),
        lot.unwrap_or(end),
    );
    let to = remark(near, to).unwrap_or(to);
    let labels = near.labels(front.from, to);
    let is_labelled = labels.has(Label::Address) && !labels.has(Label::Place);
    let is_end = lot.is_some()
        || to > end
        || ends_word(near, end)
        || behind(near, end, &ENDS.behind).is_some();
    let is_one = if front.is_road {
        front.has_place || is_labelled || has_flat
    } else {
        // `맛집 거리 1번지` is the best one, and no place.
        let is_best = second.is_none() && is(&near.letters()[run.from..run.to], "1");
        let is_lot = lot.is_some() && !is_best;
        is_lot || (front.has_place && (second.is_some() || lot.is_some())) || is_labelled
    };
    if !is_one || !is_end {
        return None;
    }
    let is_pupil = |from: usize, to: usize| look.has_pupil(from, to);
    let is_office = || {
        has_post(near, front.from)
            || near.is_office((front.from, to), Label::Place, &is_pupil)
            || near.is_office((front.from, to), Label::Office, &is_pupil)
    };
    let grade = if is_labelled || has_flat {
        Grade::Sure
    } else if is_office() {
        Grade::Office
    } else {
        Grade::Ask
    };
    Some(Found {
        from: front.from,
        to,
        kind: Kind::Address,
        grade,
    })
}

/// A house and a flat without a road, behind the word for an address: `주소: 가나아파트 101동 1202호`.
fn named_flat(look: &Look<'_>, at: usize) -> Option<Found> {
    let near = &look.near;
    let run = near.runs.get(at)?;
    let mut from = near.end_of_word(run.from, Label::Address, BEFORE)?;
    while from < run.from && !is_letter_or_number(near.letters()[from].c) {
        from += 1;
    }
    let (to, has_flat) = flats(near, at, run.from);
    has_flat.then_some(Found {
        from,
        to,
        kind: Kind::Address,
        grade: Grade::Sure,
    })
}

/// Finds the cells that are addresses by what stands over them or beside them. What is something else
/// already is left out.
pub(super) fn find_cells(look: &mut Look<'_>) {
    let near = &look.near;
    let parts = near
        .folded
        .parts
        .iter()
        .filter(|part| is_cell(near, **part));
    let mut pieces = Vec::new();
    for part in parts {
        let mut from = part.from;
        for free in look.taken[part.from..part.to].split(|is_taken| *is_taken) {
            pieces.push((from, from + free.len()));
            from += free.len() + 1;
        }
    }
    for (mut from, mut to) in pieces {
        let letters = look.near.letters();
        let is_sign = |at: usize| !is_letter_or_number(letters[at].c);
        while from < to && is_sign(from) {
            from += 1;
        }
        while from < to && is_sign(to - 1) && letters[to - 1].c != ')' {
            to -= 1;
        }
        if from == to {
            continue;
        }
        let grade = {
            let is_pupil = |from: usize, to: usize| look.has_pupil(from, to);
            let is_office = look.near.is_office((from, to), Label::Office, &is_pupil);
            if is_office {
                Grade::Office
            } else {
                Grade::Sure
            }
        };
        look.take(Found {
            from,
            to,
            kind: Kind::Address,
            grade,
        });
    }
}

/// Whether all of `part` is an address. Beside the word for one it has to have a number: in a row of heads
/// another one stands there.
fn is_cell(near: &Near, part: Part) -> bool {
    let has_digit = || {
        let mut letters = near.letters()[part.from..part.to].iter();
        letters.any(|letter| letter.c.is_ascii_digit())
    };
    near.is_below_address(part) || (near.is_beside_address(part) && has_digit())
}

/// The names of the road or the lot, and of the places before it, which end at the number at `to`.
fn front(near: &Near, to: usize) -> Option<Front> {
    let folded = &near.folded;
    let under = ENDS
        .under
        .iter()
        .find_map(|word| folded.ends_with(to, word, Gap::Line));
    let end = under.unwrap_or(to);
    if folded.letters.get(end)?.gap > Gap::Line {
        return None;
    }
    let is_road = before(near, end, &WORDS.road);
    if !is_road && !before(near, end, &ENDS.lot) {
        return None;
    }
    if before(near, end, &ENDS.no_road) {
        return None;
    }
    let mut from = word(near, end);
    // `마바로 12번길`
    let letters = near.letters();
    if letters[from].c.is_ascii_digit() && letters[from].gap <= Gap::Space {
        let is_branch = before(near, end, &ENDS.branch) && before(near, from, &WORDS.road);
        from = if is_branch {
            word(near, from)
        } else {
            return None;
        };
    }
    // `가나시다라구마바로`, all in one.
    let inside = letters[from + 1..end.saturating_sub(2).max(from + 1)].iter();
    let mut has_place = end - from > ROAD + 2
        && inside
            .map(|letter| letter.c)
            .any(|c| ENDS.place.iter().any(|place| place.contains(c)));
    if end - from < 2 || (is_road && end - from < ROAD && !before(near, from, &ENDS.place)) {
        return None;
    }
    let is_short = end - from < ROAD;
    for _ in 0..PLACES {
        let Some(gap) = letters.get(from).map(|letter| letter.gap) else {
            break;
        };
        let begin = word(near, from);
        let is_word = || {
            ENDS.no_place
                .iter()
                .any(|word| is(&letters[begin..from], word))
        };
        let is_place = before(near, from, &ENDS.place) && !is_word();
        if gap > Gap::Line || gap <= Gap::Unseen || !(is_place || before(near, from, &ENDS.more)) {
            break;
        }
        if from - begin < 2
            || !letters[begin..from]
                .iter()
                .all(|letter| is_syllable(letter.c))
        {
            break;
        }
        has_place |= is_place;
        from = begin;
    }
    (!is_short || !is_road || has_place).then_some(Front {
        from,
        has_place,
        is_road,
    })
}

fn is(letters: &[Letter], word: &str) -> bool {
    letters.iter().map(|letter| letter.c).eq(word.chars())
}

/// Where the word begins that ends at `to`.
fn word(near: &Near, to: usize) -> usize {
    let letters = near.letters();
    let mut from = to.saturating_sub(1);
    while from > 0
        && to - from < LONGEST
        && letters[from].gap <= Gap::Unseen
        && (is_letter_or_number(letters[from - 1].c) || letters[from - 1].c == '\u{B7}')
    {
        from -= 1;
    }
    from
}

/// Whether one of `ends` stands before `to`, joined to what is before it.
fn before(near: &Near, to: usize, ends: &[&str]) -> bool {
    ends.iter().any(|word| {
        // The gap behind the word may be wider than one within it.
        let Some(from) = to.checked_sub(word.chars().count()) else {
            return false;
        };
        near.folded.begins_with(
            from + 1,
            word.get(first(word)..).unwrap_or_default(),
            Gap::Unseen,
        ) == Some(to)
            && word.chars().next() == near.letters().get(from).map(|letter| letter.c)
    })
}

/// How many bytes the first letter of `word` has.
fn first(word: &str) -> usize {
    word.chars().next().map_or(0, char::len_utf8)
}

/// Where the one of `words` ends that is joined to the letter before `to`.
fn behind(near: &Near, to: usize, words: &[&str]) -> Option<usize> {
    words
        .iter()
        .find_map(|word| near.folded.begins_with(to, word, Gap::Space))
}

/// Takes the house, the floor and the flat that stand behind `to`, from the digits `at` on. Tells where
/// they end and whether there was more than a floor.
fn flats(near: &Near, at: usize, mut to: usize) -> (usize, bool) {
    let letters = near.letters();
    let mut has_flat = false;
    let mut at = at;
    for _ in 0..FLATS {
        let Some(run) = near.runs.get(at) else {
            break;
        };
        let is_near = run.from - to <= FLAT
            && run.len() <= NUMBER
            && near.folded.widest(to.saturating_sub(1), run.to) <= Gap::Line;
        if !is_near {
            break;
        }
        let is_flat = |word: &&str| {
            let end = near.folded.begins_with(run.to, word, Gap::Space)?;
            ends_word(near, end).then_some(end)
        };
        let flat = [WORDS.house, WORDS.flat];
        if let Some(end) = flat.iter().find_map(is_flat) {
            (to, has_flat) = (end, true);
            at += 1;
        } else if let Some(end) = ENDS.floor.iter().find_map(is_flat) {
            to = end;
            at += 1;
        } else if letters.get(to).is_some_and(|sign| sign.c == ',')
            && run.from == to + 1
            && let Some(second) = near.runs.get(at + 1)
            && second.len() <= NUMBER
            && second.len() > 2
            && join(near, at) == Some(Join::Dash)
        {
            // `마바로 12, 101-1202`
            (to, has_flat) = (second.to, true);
            at += 2;
        } else {
            break;
        }
    }
    (to, has_flat)
}

/// Where the remark in brackets ends that stands behind `to`, when the name of a lot is in it.
fn remark(near: &Near, to: usize) -> Option<usize> {
    let letters = near.letters();
    let within = letters.get(to..letters.len().min(to + REMARK))?;
    let is_open = within
        .first()
        .is_some_and(|sign| sign.c == '(' && sign.gap <= Gap::Space);
    let end = within.iter().position(|letter| letter.c == ')')?;
    let has_lot = (2..=end).any(|at| {
        let is_last = at == end || !is_syllable(within[at].c);
        is_last && before(near, to + at, &ENDS.lot)
    });
    let is_joined = near.folded.widest(to, to + end + 1) <= Gap::Space;
    (is_open && has_lot && is_joined).then_some(to + end + 1)
}

/// Whether the number of a post district is before `from`, as at the foot of official letters.
fn has_post(near: &Near, from: usize) -> bool {
    let letters = near.letters();
    let mut end = from;
    while end > 0 && from - end < 2 && !is_letter_or_number(letters[end - 1].c) {
        end -= 1;
    }
    let run = near.run_before(end).map(|run| near.runs[run]);
    run.is_some_and(|run| run.len() == POST && is_post(near, run.from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_section_of_the_words_is_read() {
        let ends = &*ENDS;
        let all = [
            &ends.place,
            &ends.no_place,
            &ends.more,
            &ends.lot,
            &ends.under,
            &ends.branch,
            &ends.lot_behind,
            &ends.behind,
            &ends.no_road,
            &ends.floor,
        ];
        let lines = ADDRESS.lines().map(str::trim);
        let lines = lines.filter(|line| !line.is_empty() && !line.starts_with(['#', '[']));
        assert!(all.iter().all(|section| !section.is_empty()));
        assert_eq!(
            lines.count(),
            all.iter().map(|section| section.len()).sum::<usize>()
        );
    }
}
