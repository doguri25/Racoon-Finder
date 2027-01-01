//! Names that stand side by side: whether those of a file are a group, and who else is meant where one name
//! is clear and the next one is in doubt, or is only a part of a name.
//!
//! In a row nobody may be passed over in silence: the one whose name is clear would have handed in, and the
//! others would be called missing with nothing left to look at.

use super::look::Look;
use super::marks::{MARKS, holds};
use super::names::{Found, Part};
use super::numbers;
use super::seen::{word_length, word_start};

/// How one place is beside another.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Row {
    /// Other words are between them.
    Apart,
    /// Only a space or a sign is, as it is between any two words.
    Beside,
    /// What stands between the names of a list: a comma, `과`.
    Listed,
}

impl Look<'_> {
    /// Whether the file says that it is of a group: `1모둠`.
    fn is_said(&self) -> bool {
        numbers::is_of_a_group(self.text, &self.numbers.ends)
    }

    /// Whether it says that it is about those who are named: `동료평가`.
    fn is_about_somebody(&self) -> bool {
        MARKS.about.iter().any(|word| holds(self.text, word))
    }

    /// How a name that ends at `from` is beside what starts at `to`. Numbers between them are no words.
    fn row(&self, from: usize, to: usize) -> Row {
        let mut stated = self.numbers.stated.iter();
        let is_word = |at: &usize| {
            let is_in_number = stated.any(|stated| (stated.from..stated.to).contains(at));
            self.text[*at].is_alphabetic() && !is_in_number
        };
        if from > to {
            return Row::Apart;
        }
        let between = &self.text[from..to];
        let word: Vec<char> = (from..to).filter(is_word).map(|at| self.text[at]).collect();
        let is_listed = between.iter().any(|c| ",&+/;\u{B7}".contains(*c));
        // `김하늘이, 한별이`: joined to the name, and not the next word.
        let is_joined = between.starts_with(&word);
        if MARKS.and.contains(word.as_slice()) {
            Row::Listed
        } else if word.is_empty() || is_joined && MARKS.behind.contains(word.as_slice()) {
            if is_listed { Row::Listed } else { Row::Beside }
        } else {
            Row::Apart
        }
    }

    /// How what stands `from` one place `to` another is beside the nearest of `names` before it and behind it.
    fn rows(&self, from: usize, to: usize, names: &[Found]) -> [Row; 2] {
        let before = names.iter().filter(|name| name.to <= from);
        let behind = names.iter().filter(|name| name.from >= to);
        [
            before.map(|name| self.row(name.to, from)).max(),
            behind.map(|name| self.row(to, name.from)).max(),
        ]
        .map(|row| row.unwrap_or(Row::Apart))
    }

    /// Whether a name in doubt stays one beside a name that is clear. What is only a part of another word
    /// (`과목이수`) does not, but where the next name of a row would stand the word is no reason to forget it.
    pub(super) fn counts(&self, found: &Found) -> bool {
        if self.is_about(found) {
            return true;
        }
        let rest = self.rest(found.to);
        if MARKS.is_school(rest) {
            return false;
        }
        let name = self.name(found);
        let is_word = name.is_word();
        let [before, behind] = self.rows(found.from, found.to, &self.found);
        let ahead = &self.text[..found.from];
        let starts = before > Row::Apart
            || self.starts_word(found.from)
            || !is_word && MARKS.ends_with_work(&ahead[word_start(ahead)..]);
        let ends = self.ends_word(found.to)
            || MARKS.behind.contains(rest)
            || behind > Row::Apart
            // `한별발표`. Of `정의로운` nobody knows that it is no name.
            || MARKS.starts_known(rest) && (!is_word || before > Row::Apart || self.is_said());
        if starts && ends {
            return true;
        }
        if is_word {
            let is_next = self.found.iter().any(|other| other.to == found.from);
            return is_next && name.length() > 2;
        }
        before > Row::Apart || behind == Row::Listed || self.is_said()
    }

    /// The letters that are joined to what ends at `at`.
    fn rest(&self, at: usize) -> &[char] {
        let rest = &self.text[at..];
        &rest[..word_length(rest)]
    }

    /// Whether the names are those of a group: side by side, or with their numbers.
    pub(super) fn is_group(&self, names: &[Found]) -> bool {
        if self.is_about_somebody() {
            return false;
        }
        let is_said = self.is_said();
        names.windows(2).all(|pair| {
            let [one, other] = pair else { return false };
            let numbers = [self.own(one), self.own(other)];
            let is_free = is_said || numbers.iter().all(Option::is_some);
            let between = (one.to..other.from).filter(|at| {
                let is_in = |stated: &&numbers::Stated| (stated.from..stated.to).contains(at);
                !numbers.iter().flatten().any(is_in)
            });
            let has_number = numbers
                .iter()
                .flatten()
                .any(|stated| stated.from >= one.to && stated.to <= other.from);
            between.map(|at| self.text[at]).all(|c| match c {
                ' ' | ',' | '&' | '+' | '/' | ';' | '\u{B7}' => true,
                '(' | ')' | '[' | ']' => is_free || has_number,
                '_' | '-' | '.' => is_free,
                _ => false,
            })
        })
    }

    /// Whether one of `others` is in a row with `owner`, the only one who has a number there. The number
    /// says who of them has written first, and not that the others have not.
    pub(super) fn has_fellow(&self, owner: &Found, others: &[Found]) -> bool {
        let is_about = self.is_about_somebody();
        let mut others = others.iter().filter(|other| other.name != owner.name);
        others.any(|other| {
            let one = std::slice::from_ref(other);
            let [before, behind] = self.rows(owner.from, owner.to, one);
            match before.max(behind) {
                Row::Listed => true,
                Row::Beside => !is_about,
                Row::Apart => self.is_said(),
            }
        })
    }

    /// The pupils who seem to be named in a row with `names`, or anywhere in the name of a file of a group,
    /// by less than a whole name: `1모둠 김하늘 민수`. Where one is, everybody is told to whom a word points.
    pub(super) fn fellows(&self, names: &[Found]) -> Vec<usize> {
        let is_said = self.is_said();
        let is_about = self.is_about_somebody();
        let row = |from: usize, to: usize| {
            // What is joined to a name (`김하늘이 사는 곳`) is hardly ever another one.
            let apart = names
                .iter()
                .filter(|name| name.to < from || name.from > to)
                .copied();
            let [before, behind] = self.rows(from, to, &apart.collect::<Vec<Found>>());
            if is_said {
                Row::Listed
            } else {
                before.max(behind)
            }
        };
        let heads: Vec<usize> = self.heads().collect();
        let word_end = |head: usize| head + self.rest(head).len();
        // Nearly every file ends here, before a word is looked up.
        if !heads
            .iter()
            .any(|head| row(*head, word_end(*head)) > Row::Apart)
        {
            return Vec::new();
        }
        let named = names.iter().flat_map(|found| &self.name(found).owners);
        let named: Vec<&usize> = named.collect();
        let mut is_one = false;
        let mut fellows = Vec::new();
        for (part, _) in heads.iter().flat_map(|head| self.parts(*head)) {
            let Part { from, to, owners } = part;
            // `김하늘 하늘 사진`: who is there already is no second one.
            if owners.iter().any(|owner| named.contains(&owner)) {
                continue;
            }
            let rest = self.rest(to);
            let ends = MARKS.behind.contains(rest) || MARKS.starts_known(rest) || rest.is_empty();
            let is_everyday = MARKS.given.contains(&self.text[from..to]);
            if is_everyday && !ends {
                continue;
            }
            // `김하늘 바다 그림` is what it shows, `김하늘 민수의 모험` what it is called, and
            // `김하늘 민수 생일` whom it is about.
            let is_title = is_everyday || is_about || MARKS.of.contains(rest);
            is_one |= match row(from, to) {
                Row::Listed => true,
                Row::Beside => ends && !is_title,
                Row::Apart => false,
            };
            for owner in owners {
                if !fellows.contains(&owner) {
                    fellows.push(owner);
                }
            }
        }
        fellows.retain(|_| is_one);
        fellows
    }
}
