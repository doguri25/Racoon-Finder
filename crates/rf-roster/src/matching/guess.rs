//! What is left to go by when no name is there as a whole: a number, a given name, a name with a wrong
//! letter. All of it is only enough to ask, but for a school number that nothing is against.
//!
//! Everything that is there is told and not only the best of it: a pupil who may have handed in must not
//! be called missing.

use super::Why;
use super::look::Look;
use super::marks::MARKS;
use super::names::{Found, Part};
use super::numbers::{Can, Form, Stated};
use super::seen::word_length;
use super::told::{Say, Told};
use crate::class::Class;
use crate::key::is_syllable;
use crate::words::WORDS;

/// What points to a pupil, the strongest first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    School,
    Doubtful(usize),
    Near,
    Given,
    Number,
}

/// A pupil with what points there.
struct Hint {
    owner: usize,
    kinds: Vec<Kind>,
}

#[derive(Default)]
struct Hints(Vec<Hint>);

impl Hints {
    fn add(&mut self, owner: usize, kind: Kind) {
        match self.0.iter_mut().find(|hint| hint.owner == owner) {
            Some(hint) if hint.kinds.contains(&kind) => {}
            Some(hint) => hint.kinds.push(kind),
            None => self.0.push(Hint {
                owner,
                kinds: vec![kind],
            }),
        }
    }
}

impl Look<'_> {
    /// Whose the file may be. `doubtful` are names that may be none, with what is doubtful about them.
    pub(super) fn guess(&self, doubtful: &[(Found, Why)]) -> Told {
        let mut stated = self.numbers.stated.iter();
        if doubtful.is_empty() && stated.any(|stated| self.is_elsewhere(stated)) {
            return Told {
                is_elsewhere: true,
                ..Told::new(Say::Nobody)
            };
        }
        let mut hints = Hints::default();
        for (place, (found, _)) in doubtful.iter().enumerate() {
            let owners = self.settled(found).owners.into_iter();
            for owner in owners.filter(|owner| !self.all.pupils[*owner].left) {
                hints.add(owner, Kind::Doubtful(place));
            }
            if self.is_cut(found) {
                for owner in self.longer(found) {
                    hints.add(owner, Kind::Near);
                }
            }
        }
        for owner in self
            .cut_word()
            .map_or(&[][..], |word| self.all.names.longer(word))
        {
            hints.add(*owner, Kind::Near);
        }
        let heads: Vec<usize> = self.heads().collect();
        for (part, kind) in heads.iter().flat_map(|head| self.parts(*head)) {
            for owner in part.owners {
                hints.add(owner, kind);
            }
        }
        for stated in &self.numbers.stated {
            self.add_number(stated, &mut hints);
        }
        if doubtful.is_empty()
            && !self.is_list
            && let Some(owner) = school_number(&hints)
            && !heads.iter().any(|head| self.is_unknown_name(*head, owner))
        {
            return Told::new(Say::Sure(vec![owner], Why::SchoolNumber));
        }
        ordered(hints, doubtful)
    }

    /// Where the words begin.
    pub(super) fn heads(&self) -> impl Iterator<Item = usize> {
        let is_head = |at: &usize| self.text[*at].is_alphabetic() && self.starts_word(*at);
        (0..self.text.len()).filter(is_head)
    }

    /// The pupils to whom less than a whole name points at `head`.
    pub(super) fn parts(&self, head: usize) -> impl Iterator<Item = (Part, Kind)> {
        let is_taken = |from: usize, to: usize, by: usize| {
            let mut names = self
                .found
                .iter()
                .filter(|name| self.name(name).length() >= by);
            names.any(|name| name.from < to && from < name.to)
        };
        let near = self.all.names.near(self.text, head).into_iter();
        let near = near.filter(move |near| !is_taken(near.from, near.to, near.to - near.from));
        let given = self.all.names.given(self.text, head);
        let given = given.filter(|given| !is_taken(given.from, given.to, 0));
        let near = near.map(|part| (part, Kind::Near));
        near.chain(given.map(|part| (part, Kind::Given)))
    }

    fn add_number(&self, stated: &Stated, hints: &mut Hints) {
        if !stated.can.has(Can::HINT) {
            return;
        }
        for owner in self.all.with_number(stated) {
            let is_whole = stated.form == Form::Full && self.all.is_exactly(stated, owner);
            hints.add(owner, if is_whole { Kind::School } else { Kind::Number });
        }
    }

    /// Whether the number says that the file is of a class that is not in the list.
    fn is_elsewhere(&self, stated: &Stated) -> bool {
        stated.can.has(Can::DENY) && stated.room.is_some() && self.all.is_of_no_class(stated)
    }

    /// Whether the word at `head` looks like the name of somebody who is not in the list: three syllables
    /// with a family name in front, no word that is known, and behind them nothing but what is joined to a
    /// name (`강도윤의`, `강도윤독서록`).
    fn is_unknown_name(&self, head: usize, owner: usize) -> bool {
        let word = &self.text[head..];
        let word = &word[..word_length(word)];
        let Some((name, rest)) = word.split_at_checked(3) else {
            return false;
        };
        let is_name = name.iter().all(|c| is_syllable(*c))
            && WORDS.families.contains(name[0].to_string().as_str())
            && !MARKS.is_known(name)
            && MARKS.hiding_at(word).is_none()
            && (rest.is_empty()
                || !MARKS.is_verb(name) && MARKS.behind.contains(rest)
                || MARKS.starts_known(rest));
        // `하늘이꺼` and `김하눌` are the pupil's own.
        let mut parts = self.parts(head);
        is_name && !parts.any(|(part, _)| part.owners.contains(&owner))
    }
}

/// The only pupil with the school number, when everything else that is there points there as well.
fn school_number(hints: &Hints) -> Option<usize> {
    let mut schools = hints
        .0
        .iter()
        .filter(|hint| hint.kinds.contains(&Kind::School));
    let school = schools.next().filter(|_| schools.next().is_none())?;
    let others = hints.0.iter().flat_map(|hint| &hint.kinds);
    let mut others = others.filter(|kind| **kind != Kind::School);
    others
        .all(|kind| school.kinds.contains(kind))
        .then_some(school.owner)
}

/// The hints as a question, the likeliest first: those to whom most points.
fn ordered(mut hints: Hints, doubtful: &[(Found, Why)]) -> Told {
    for hint in &mut hints.0 {
        hint.kinds.sort();
    }
    hints.0.sort_by_key(|hint| {
        let first = hint.kinds.first().copied();
        let is_late = first.is_some_and(|kind| kind >= Kind::Near);
        (is_late, std::cmp::Reverse(hint.kinds.len()), first)
    });
    let Some(first) = hints.0.first().and_then(|hint| hint.kinds.first()).copied() else {
        return Told::new(Say::Nobody);
    };
    let why = match first {
        Kind::Doubtful(place) => doubtful.get(place).map_or(Why::InAWord, |(_, why)| *why),
        Kind::Near => Why::OneLetter,
        Kind::Given => Why::GivenNameOnly,
        Kind::School | Kind::Number => Why::NumberOnly,
    };
    let of_first = hints.0.iter().filter(|hint| hint.kinds.contains(&first));
    Told {
        named: of_first.map(|hint| hint.owner).collect(),
        ..Told::new(Say::Ask(
            hints.0.iter().map(|hint| hint.owner).collect(),
            why,
        ))
    }
}

/// What a class is called in a number: the parts that are known.
pub(super) fn says_class(stated: &Stated, class: &Class) -> Option<bool> {
    let same = |one: Option<u8>, other: Option<u8>| one.zip(other).map(|(one, other)| one == other);
    match (
        same(stated.grade, class.grade),
        same(stated.room, class.room),
    ) {
        (Some(false), _) | (_, Some(false)) => Some(false),
        // The grade alone says too little.
        (_, Some(true)) => Some(true),
        _ => None,
    }
}
