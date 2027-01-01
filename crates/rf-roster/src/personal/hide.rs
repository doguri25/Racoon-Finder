//! What must not go to somebody else, which is more than what is found for the person: names in parts and
//! without the family name, and the numbers of pupils. What was hidden comes back in the answer, so a hit
//! too many costs little, and a miss tells who a pupil is.

use std::borrow::Cow;
use std::ops::Range;

use super::digits::is_whole;
use super::{Finder, Found, Grade, Hit, Kind, Look, ToHide, sensitive};
use crate::fold::{Folded, Gap};
use crate::key::is_syllable;
use crate::names::{Beside, Way, word_end};
use crate::near::{Label, Near};
use crate::words::WORDS;

/// Grade, room and number in one: `30215`.
const SCHOOL: usize = 5;
/// How many letters around a name tell whether another one is in it: what is joined to one at the most.
const AROUND: usize = 16;
/// A sign of one byte that nobody sees.
const UNSEEN: u8 = 1;

impl Finder {
    /// What has to be hidden in `text`, in order and none over another: all that [`Finder::find`] tells but
    /// [`Kind::List`] and [`Kind::Sensitive`], and what only somebody who hides wants. Lines with a tab are
    /// rows of cells, whatever they came from.
    pub fn to_hide(&self, text: &str) -> Vec<ToHide> {
        self.to_hide_and_sensitive(text).0
    }

    /// The same, and what [`Finder::sensitive`] tells, for which the text is looked through only once.
    pub(crate) fn to_hide_and_sensitive(&self, text: &str) -> (Vec<ToHide>, Vec<Range<usize>>) {
        // It always ends, so nobody asks.
        let Some(mut look) = self.look(&unmarked(text), None, true, &|| false) else {
            return Default::default();
        };
        look.find_numbers();
        look.find_school_numbers();
        look.find_given();
        let mut all: Vec<ToHide> = look
            .found
            .iter()
            .map(|found| look.to_hide(found, text))
            .collect();
        all.sort_by_key(|one| one.hit.at.start);
        let folded = &look.near.folded;
        let words = sensitive::words_of(folded).into_iter();
        let words = words.map(|(from, to)| folded.place(from, to));
        (all, words.collect())
    }

    /// The first names within the bytes `at` of `text`, in which the person sees no whole name.
    pub(crate) fn given_within(&self, text: &str, at: &Range<usize>) -> Vec<ToHide> {
        let (Some(before), Some(name), Some(behind)) = (
            text.get(..at.start),
            text.get(at.clone()),
            text.get(at.end..),
        ) else {
            return Vec::new();
        };
        // In one piece it has no beginning of another name.
        if name.chars().all(is_syllable) {
            return Vec::new();
        }
        let from = before.char_indices().rev().take(AROUND).last();
        let from = from.map_or(at.start, |(from, _)| from);
        let to = behind.char_indices().nth(AROUND);
        let to = to.map_or(text.len(), |(to, _)| at.end + to);
        let Some(near) = Near::of(&text[from..to], None, &|| false) else {
            return Vec::new();
        };
        let given = self.names.given(&near, &[]).into_iter();
        let given = given.map(|(first, last, _)| {
            let place = near.folded.place(first, last);
            ToHide {
                hit: Hit {
                    kind: Kind::GivenName,
                    grade: Grade::Ask,
                    at: from + place.start..from + place.end,
                },
                back: given_back(&near.folded, first, last),
            }
        });
        let given = given.filter(|one| at.start <= one.hit.at.start && one.hit.at.end <= at.end);
        given.collect()
    }
}

impl Look<'_> {
    fn to_hide(&self, found: &Found, text: &str) -> ToHide {
        let hit: Hit = self.hit(found);
        let first = self.named.partition_point(|named| named.from < found.from);
        let named = self.named.get(first).filter(|named| {
            matches!(found.kind, Kind::Name(_)) && (named.from, named.to) == (found.from, found.to)
        });
        let back = named.and_then(|named| {
            let widest = self.near.folded.widest(found.from, found.to);
            let is_split = self.near.folded.is_split(found.from, found.to);
            match named.way {
                Way::Marked => None,
                Way::Together if widest != Gap::Unseen && !is_split => None,
                Way::Spread => on_one_line(text.get(hit.at.clone())?),
                _ => Some(named.shown.to_owned()),
            }
        });
        let given = || given_back(&self.near.folded, found.from, found.to);
        let back = back.or_else(|| given().filter(|_| found.kind == Kind::GivenName));
        ToHide { hit, back }
    }

    /// Finds the numbers of the pupils that stand beside their names, and in the rows of them.
    fn find_numbers(&mut self) {
        let mut beside = Vec::new();
        for named in &self.named {
            let numbers = [
                Beside::before(&self.near, named.from),
                Beside::behind(&self.near, named.to),
            ];
            let is_own = |number: &Beside| named.number == Some(number.number);
            let later = self.behind_word(named.to).filter(is_own);
            for number in numbers.into_iter().chain([later]).flatten() {
                let is_own = is_own(&number);
                // What may be no name has no number, unless it is the right one.
                if is_own || (named.is_sure && !self.is_something_else(&number)) {
                    beside.push((number.from, number.to));
                }
            }
        }
        let rows = self.named.iter().filter(|named| named.is_sure);
        let mut rows: Vec<usize> = rows
            .filter_map(|named| self.near.part(named.from)?.row)
            .collect();
        rows.dedup();
        for row in rows {
            let parts = self.near.folded.rows[row].parts.clone();
            for part in &self.near.folded.parts[parts] {
                let Some(at) = self.near.run_at(part.from) else {
                    continue;
                };
                let run = self.near.runs[at];
                let number = self
                    .near
                    .folded
                    .begins_with(run.to, WORDS.number, Gap::Space);
                let is_numbered = run.len() <= 2 && number == Some(part.to);
                let is_triple =
                    || Beside::whole(&self.near, at).is_some_and(|triple| triple.to == part.to);
                let is_headed = || {
                    let head = self.near.head(*part);
                    run.to == part.to
                        && run.len() <= SCHOOL
                        && head.is_some_and(|head| head.has(Label::Number))
                };
                if is_numbered || is_triple() || is_headed() {
                    beside.push((part.from, part.to));
                }
            }
        }
        self.take_numbers(beside);
    }

    /// The number behind the word that a name ending at `to` is in: `하늘이(15번)`.
    fn behind_word(&self, to: usize) -> Option<Beside> {
        let end = word_end(&self.near, to);
        (end > to).then(|| Beside::behind(&self.near, end))?
    }

    /// Whether the column of a number beside a name says that it is none of a pupil: a score.
    fn is_something_else(&self, number: &Beside) -> bool {
        let part = self.near.part(number.from);
        let head = part.and_then(|part| self.near.head(part));
        number.is_plain
            && head.is_some_and(|head| head.has(Label::Other) && !head.has(Label::Number))
    }

    /// Finds grade, room and number of a pupil of the lists, wherever they stand.
    fn find_school_numbers(&mut self) {
        let roll = &self.finder.roll;
        let mut numbers = Vec::new();
        for (at, run) in self.near.runs.iter().enumerate() {
            if run.len() == SCHOOL && !run.is_spread {
                let digits = self.near.letters()[run.from..run.to].iter();
                let digit = |from: usize, to: usize| {
                    let digits = digits.clone().skip(from).take(to - from);
                    digits
                        .filter_map(|letter| letter.c.to_digit(10))
                        .fold(0, |all, digit| all * 10 + digit)
                };
                let small = |from, to| u8::try_from(digit(from, to)).unwrap_or(u8::MAX);
                let pupil = (small(0, 1), small(1, 3), u16::from(small(3, 5)));
                if roll.contains(&pupil) && is_whole(&self.near, run.from, run.to, true) {
                    numbers.push((run.from, run.to));
                }
            } else if run.len() <= 2
                && let Some(triple) = Beside::whole(&self.near, at)
                && triple
                    .class
                    .is_some_and(|(grade, room)| roll.contains(&(grade, room, triple.number)))
                && !self.is_dashed(triple.from)
            {
                numbers.push((triple.from, triple.to));
            }
        }
        self.take_numbers(numbers);
    }

    /// Whether the digits at `from` have a dash behind them. `3-2-15` is a day or a chapter as well.
    fn is_dashed(&self, from: usize) -> bool {
        let run = self.near.run_at(from).map(|at| self.near.runs[at]);
        let behind = run.and_then(|run| self.near.letters().get(run.to));
        behind.is_some_and(|sign| sign.c == '-')
    }

    fn take_numbers(&mut self, numbers: Vec<(usize, usize)>) {
        for (from, to) in numbers {
            self.take(Found {
                from,
                to,
                kind: Kind::SchoolNumber,
                grade: Grade::Sure,
            });
        }
    }

    /// Finds the names without the family name, and the numbers beside them.
    fn find_given(&mut self) {
        let given = self.finder.names.given(&self.near, &self.named);
        for (from, to, numbers) in given {
            let beside = [
                Beside::before(&self.near, from),
                Beside::behind(&self.near, to),
                self.behind_word(to),
            ];
            let beside = beside.into_iter().flatten();
            let own = beside.filter(|beside| numbers.contains(&beside.number));
            let own: Vec<_> = own.map(|beside| (beside.from, beside.to)).collect();
            let is_taken = !self.take(Found {
                from,
                to,
                kind: Kind::GivenName,
                grade: Grade::Ask,
            });
            if !is_taken {
                self.take_numbers(own);
            }
        }
    }
}

/// What a first name comes back as when the end of a line was in it. All its letters are syllables, which
/// are compared as they are written.
fn given_back(folded: &Folded, from: usize, to: usize) -> Option<String> {
    let is_cut = folded.widest(from, to) >= Gap::Line;
    let letters = &folded.letters[from..to];
    is_cut.then(|| letters.iter().map(|letter| letter.c).collect())
}

/// `text` without the marks of the web within its numbers, `010\-0000\-1234` and `991231-**3000002**`. In the
/// place of each is something unseen that is as long, so that every letter keeps its place.
fn unmarked(text: &str) -> Cow<'_, str> {
    if !text.contains(['*', '\\']) {
        return Cow::Borrowed(text);
    }
    let mut bytes = text.as_bytes().to_vec();
    let is_of_number = |byte: Option<&u8>| {
        byte.is_some_and(|byte| byte.is_ascii_digit() || matches!(byte, b'-' | b'.'))
    };
    let mut at = 0;
    while let Some(byte) = bytes.get(at) {
        let before = at.checked_sub(1).and_then(|before| bytes.get(before));
        let count = match byte {
            b'*' if is_of_number(before) => {
                let stars = bytes[at..].iter().take_while(|byte| **byte == b'*');
                let count = stars.count();
                // A digit that somebody covered is a star as well.
                let is_mark = count <= 3 && is_of_number(bytes.get(at + count));
                if is_mark {
                    count
                } else {
                    at += count;
                    continue;
                }
            }
            b'\\' if bytes.get(at + 1).is_some_and(u8::is_ascii_punctuation) => 1,
            _ => 0,
        };
        bytes[at..at + count].fill(UNSEEN);
        at += count.max(1);
    }
    String::from_utf8(bytes).map_or(Cow::Borrowed(text), Cow::Owned)
}

/// `text` with its line ends and tabs as spaces; `None` when it has none.
fn on_one_line(text: &str) -> Option<String> {
    let ends = ['\n', '\r', '\t'];
    text.contains(ends).then(|| {
        let words: Vec<&str> = text.split(ends).map(str::trim).collect();
        let words = words.into_iter().filter(|word| !word.is_empty());
        words.collect::<Vec<_>>().join(" ")
    })
}
