//! What stands beside the names in the name of a file, and what it says about them.

use super::marks::{MARKS, holds};
use super::names::{Besides, Found, Name};
use super::numbers::{self, Can, Form, Numbers, Stated};
use super::seen::{bare, short_name, starting, word_length, word_start};
use super::{Matcher, Why};

/// The name of a file, or a line of a text, with the names and the numbers in it.
pub(super) struct Look<'a> {
    pub(super) all: &'a Matcher,
    /// What is looked at: without the ending, and without `(1)` and `최종` behind it.
    pub(super) text: &'a [char],
    /// With them.
    pub(super) whole: &'a [char],
    pub(super) found: Vec<Found>,
    pub(super) numbers: Numbers,
    /// Whether it is a list of pupils that somebody made: `미제출 명단`. It is the work of none of them.
    pub(super) is_list: bool,
    /// Whether it is the name of a folder.
    is_folder: bool,
}

/// Where a number stands, as a name sees it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Before,
    After,
    Front,
    Apart,
}

/// What the numbers say about those who have a name.
pub(super) struct Settled<'a> {
    /// The pupils it can be.
    pub(super) owners: Vec<usize>,
    /// The number that is against all of them.
    pub(super) against: Option<&'a Stated>,
}

impl<'a> Look<'a> {
    pub(super) fn of_file(all: &'a Matcher, stem: &'a [char]) -> Look<'a> {
        Look::new(all, &stem[..bare(stem)], stem)
    }

    /// A folder has no ending: in `15.김하늘` the name is behind the dot.
    pub(super) fn of_folder(all: &'a Matcher, name: &'a [char]) -> Look<'a> {
        Look {
            is_folder: true,
            ..Look::of_file(all, name)
        }
    }

    pub(super) fn new(all: &'a Matcher, text: &'a [char], whole: &'a [char]) -> Look<'a> {
        let found = all.names.find(text);
        let starts: Vec<usize> = found.iter().map(|found| found.from).collect();
        let numbers = numbers::read(text, &starts);
        let mut look = Look {
            all,
            text,
            whole,
            found,
            numbers,
            is_list: MARKS.told_of.iter().any(|word| holds(text, word)),
            is_folder: false,
        };
        // `이 바다에서` is no name that was spread out: another word goes on behind it.
        let stands = |found: &Found| look.stands(found);
        let kept = look
            .found
            .iter()
            .filter(|found| !found.is_spread || stands(found));
        look.found = kept.copied().collect();
        look
    }

    pub(super) fn name(&self, found: &Found) -> &'a Name {
        self.all.names.get(found)
    }

    /// Whether a word may start at `at`.
    pub(super) fn starts_word(&self, at: usize) -> bool {
        let is_joined = at > 0 && self.text[at - 1].is_alphabetic();
        !is_joined || self.numbers.ends.contains(&at) || self.found.iter().any(|name| name.to == at)
    }

    pub(super) fn ends_word(&self, at: usize) -> bool {
        let is_joined = self.text.get(at).is_some_and(|c| c.is_alphabetic());
        !is_joined || self.found.iter().any(|name| name.from == at)
    }

    /// Whether `found` is a word by itself.
    pub(super) fn stands(&self, found: &Found) -> bool {
        self.starts_word(found.from) && self.ends_word(found.to)
    }

    /// Whether only signs are between two places.
    fn is_near(&self, from: usize, to: usize) -> bool {
        from <= to && !self.text[from..to].iter().any(|c| c.is_alphanumeric())
    }

    fn place(&self, stated: &Stated, found: &Found) -> Place {
        if self.is_near(stated.to, found.from) {
            Place::Before
        } else if self.is_near(found.to, stated.from) {
            Place::After
        } else if stated.is_front {
            Place::Front
        } else {
            Place::Apart
        }
    }

    /// Whether the number is about the name at all, whatever it says.
    fn is_about_name(&self, stated: &Stated, found: &Found) -> bool {
        match (self.place(stated, found), stated.form) {
            (Place::Before, _) | (_, Form::Full | Form::Worded | Form::Class) => true,
            (Place::After, form) => matches!(form, Form::Marked | Form::Dashed),
            (Place::Front, form) => form != Form::Plain,
            (Place::Apart, _) => false,
        }
    }

    /// The number in the list beside the name.
    pub(super) fn own(&self, found: &Found) -> Option<&Stated> {
        let name = self.name(found);
        let stands = self.stands(found);
        self.numbers.stated.iter().find(|stated| {
            let is_plain_after =
                stated.form == Form::Plain && self.place(stated, found) == Place::After;
            let is_enough = if is_plain_after {
                stands && !name.is_word()
            } else if name.is_word() {
                let helps = stated.can.has(Can::SETTLE.and(Can::LEAN));
                helps && (stated.can.has(Can::DENY) || stands)
            } else {
                true
            };
            let mut owners = name.owners.iter();
            stated.number.is_some()
                && is_enough
                && (is_plain_after || self.is_about_name(stated, found))
                && owners.any(|owner| self.all.agrees(stated, *owner))
        })
    }

    /// Whether the name has its number so clearly that the file is this pupil's, whoever else is named.
    /// `_2` behind a name may as well be the second picture.
    pub(super) fn is_owner(&self, found: &Found) -> bool {
        self.own(found).is_some_and(|stated| {
            let is_behind = self.place(stated, found) == Place::After;
            stated.can.has(Can::OWN) && !(is_behind && stated.form == Form::Plain)
        })
    }

    /// Whose the name is, by the numbers about it.
    pub(super) fn settled(&self, found: &Found) -> Settled<'_> {
        let mut owners = self.name(found).owners.clone();
        for stated in &self.numbers.stated {
            if !self.is_about_name(stated, found) || self.is_of_another(stated, found) {
                continue;
            }
            let agreeing = owners.iter().copied();
            let agreeing = agreeing.filter(|owner| self.all.agrees(stated, *owner));
            let agreeing: Vec<usize> = agreeing.collect();
            if agreeing.is_empty() {
                let is_against = owners.iter().all(|owner| self.all.denies(stated, *owner));
                if stated.can.has(Can::DENY) && is_against {
                    let against = Some(stated);
                    return Settled { owners, against };
                }
            } else if stated.can.has(Can::SETTLE) {
                owners = agreeing;
            } else if stated.can.has(Can::LEAN) {
                owners.sort_by_key(|owner| !agreeing.contains(owner));
            }
        }
        Settled {
            owners,
            against: None,
        }
    }

    /// Whether another name beside this one has that number: `3 최솔, 5 김민수`.
    fn is_of_another(&self, stated: &Stated, found: &Found) -> bool {
        let owners = &self.name(found).owners;
        let mut others = self.found.iter().filter(|other| other.name != found.name);
        !owners.iter().any(|owner| self.all.agrees(stated, *owner))
            && others.any(|other| self.own(other) == Some(stated))
    }

    /// Why the name may not say whose the file is; `None` when it does.
    pub(super) fn doubt(&self, found: &Found) -> Option<Why> {
        if self.is_list {
            return Some(Why::About);
        }
        let name = self.name(found);
        if self.own(found).is_some() {
            return None;
        }
        if self.is_about(found) {
            return Some(Why::About);
        }
        let is_sure = if found.is_torn || self.is_cut(found) {
            false
        } else if self.is_folder && self.is_all(found) {
            // `정다운`: no course and no book has a folder that says nothing else.
            true
        } else if found.is_spread {
            false
        } else if name.is_word() {
            self.is_named_as_pupil(found)
        } else if name.besides == Besides::Everyday {
            self.is_alone(found)
        } else if name.length() < 3 {
            self.stands(found)
        } else {
            !self.is_of_two_words(found)
        };
        (!is_sure).then_some(Why::InAWord)
    }

    /// Whether the file is for the pupil or about the pupil: `이바다에게`, `내 친구 이바다`.
    pub(super) fn is_about(&self, found: &Found) -> bool {
        let behind = &self.text[found.to..];
        let behind = &behind[..word_length(behind)];
        if starting(behind, &MARKS.to).is_some() || MARKS.to_all.contains(behind) {
            return true;
        }
        let before = &self.text[..found.from];
        let end = before
            .iter()
            .rposition(|c| !" .,:".contains(*c))
            .map_or(0, |at| at + 1);
        let before = &before[..end];
        let word = &before[word_start(before)..];
        // A word of one letter or of Latin ones is often the end of another word.
        let is_whole = |word: &[char]| word.len() < 2 || word[0].is_ascii();
        let mut ends = (0..word.len()).map(|at| &word[at..]);
        ends.any(|end| MARKS.friend.contains(end) && (end.len() == word.len() || !is_whole(end)))
    }

    /// Whether the name may be what a service left of a longer one in the list.
    pub(super) fn is_cut(&self, found: &Found) -> bool {
        if self.longer(found).next().is_none() {
            return false;
        }
        let rest = &self.whole[found.to..];
        let has_words_before = self.text[..found.from].iter().any(|c| c.is_alphabetic());
        cut_sign(rest) == Some(0) || rest.is_empty() && has_words_before
    }

    /// The pupils with a longer name that starts like this one.
    pub(super) fn longer(&self, found: &Found) -> impl Iterator<Item = usize> {
        let owners = &self.name(found).owners;
        let longer = self.all.names.longer(self.all.names.letters(found)).iter();
        longer.copied().filter(|owner| !owners.contains(owner))
    }

    /// Whether the class is said right before a name that is a word too, and nothing behind it:
    /// `3학년 2반 정다운`.
    fn is_named_as_pupil(&self, found: &Found) -> bool {
        let is_last = !self.text[found.to..].iter().any(|c| c.is_alphabetic());
        let is_class = |stated: &Stated| {
            let owners = &self.name(found).owners;
            stated.form == Form::Class
                && self.place(stated, found) == Place::Before
                && owners.iter().any(|owner| self.all.agrees(stated, *owner))
        };
        is_last && self.numbers.stated.iter().any(is_class)
    }

    /// Whether there are no letters but those of the name.
    fn is_alone(&self, found: &Found) -> bool {
        let others = self.text[..found.from].iter().chain(&self.text[found.to..]);
        !others.into_iter().any(|c| c.is_alphabetic())
    }

    /// Whether nothing is there but the name and a number that agrees with it.
    fn is_all(&self, found: &Found) -> bool {
        let owners = &self.name(found).owners;
        let agrees = |stated: &&Stated| owners.iter().any(|owner| self.all.agrees(stated, *owner));
        let agreeing: Vec<&Stated> = self.numbers.stated.iter().filter(agrees).collect();
        (0..self.text.len()).all(|at| {
            let is_in = |stated: &&Stated| (stated.from..stated.to).contains(&at);
            (found.from..found.to).contains(&at)
                || !self.text[at].is_alphanumeric()
                || agreeing.iter().any(is_in)
        })
    }

    /// Whether the name may be made of the end of one word and of another: `물놀이바다`. Not behind the
    /// name of a work, and not in a row of names.
    fn is_of_two_words(&self, found: &Found) -> bool {
        let before = &self.text[..found.from];
        let is_joined = before.last().is_some_and(|c| c.is_alphabetic());
        if !is_joined || !self.name(found).may_be_joined || self.numbers.ends.contains(&found.from)
        {
            return false;
        }
        if self.found.iter().any(|other| other.to == found.from) {
            return !self.found.iter().any(|other| other.from == found.to);
        }
        !MARKS.ends_with_work(&before[word_start(before)..])
    }

    /// What was cut, when a service said so: `독서록_남궁하….hwp`.
    pub(super) fn cut_word(&self) -> Option<&'a [char]> {
        let end = cut_sign(self.whole)?;
        let start = word_start(&self.whole[..end]);
        (end - start > 1).then(|| &self.whole[start..end])
    }
}

/// Where the sign of a cut stands in the stem of a name: `…`, `..`, `~1`, or a letter that was halved.
fn cut_sign(text: &[char]) -> Option<usize> {
    let is_sign = |at: &usize| match text[*at] {
        '\u{2026}' | '\u{FFFD}' => true,
        '.' => text.get(at + 1) == Some(&'.'),
        _ => false,
    };
    (0..text.len()).find(is_sign).or_else(|| short_name(text))
}
