//! Who has handed in and who has not, by whose the files are ([`matching`](crate::matching)).
//!
//! It only counts and judges nobody: two files are several, and a file that may be of a pupil keeps that
//! pupil from being called missing until a person has looked at it.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use crate::class::{Class, ClassId, Pupil, Roster, Who};
use crate::matching::{Fit, Matcher, Why};

/// So many numbers that nobody has are no pupils who left: a school gives some of them from 51 on.
const LONGEST_GAP: u16 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    In,
    Out,
    /// More than one file, and how many.
    Several(usize),
    /// Nothing is sure, but a file may be of this pupil.
    Ask,
    /// A person left the pupil out.
    Excused,
}

/// A pupil and the files that are surely of this pupil, as places in the list of files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub who: Who,
    pub state: State,
    pub files: Vec<usize>,
    /// Whether one of the files is of others too.
    pub in_group: bool,
}

/// The answer for some classes. Files are places in the list that was asked about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// The pupils in the order of the classes and their lists. Who has left is not in it.
    pub lines: Vec<Line>,
    /// The files that a person has to look at.
    pub ask: Vec<usize>,
    /// The files that may be of anybody: they stand beside those who are missing.
    pub nobody: Vec<usize>,
    /// The files that are surely of somebody who has no line here, such as a pupil of another class, or of
    /// nobody, as a person said. They leave nothing open.
    pub elsewhere: Vec<usize>,
    /// The files of several pupils.
    pub groups: Vec<usize>,
}

/// What a person decided. Both are forgotten with the window: nothing about a pupil is kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settled {
    /// Whose a file is, whatever its name says. Of nobody when the list is empty.
    pub given: HashMap<usize, Vec<Who>>,
    /// The pupils who are not waited for this time.
    pub excused: HashSet<Who>,
}

/// How many pupils and files there are. Who is left out counts in none of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub all: usize,
    /// Those of them with a file, or with several.
    pub handed: usize,
    pub several: usize,
    /// Files to look at.
    pub ask: usize,
    /// Files of nobody known.
    pub nobody: usize,
}

/// Puts together whose the files are: `fits` has one for each file.
pub fn tally(classes: &[&Class], fits: &[Fit], settled: &Settled) -> Tally {
    let pupils = classes.iter().flat_map(|class| {
        let here = class.pupils.iter().filter(|pupil| !pupil.left);
        here.map(|pupil| Who {
            class: class.id,
            pupil: pupil.id,
        })
    });
    let lines = pupils.map(|who| Line {
        who,
        state: State::Out,
        files: Vec::new(),
        in_group: false,
    });
    let mut tally = Tally {
        lines: lines.collect(),
        ..Tally::default()
    };
    let places = tally.lines.iter().enumerate();
    let places: HashMap<Who, usize> = places.map(|(at, line)| (line.who, at)).collect();
    let mut asked: HashSet<Who> = HashSet::new();
    for (file, fit) in fits.iter().enumerate() {
        let who = match (settled.given.get(&file), fit) {
            (Some(given), _) => given,
            (None, Fit::Sure { who, .. }) => who,
            (None, Fit::Ask { who, .. }) => {
                asked.extend(who);
                tally.ask.push(file);
                continue;
            }
            (None, Fit::Nobody) => {
                tally.nobody.push(file);
                continue;
            }
        };
        let different: HashSet<Who> = who.iter().copied().collect();
        let in_group = different.len() > 1;
        if in_group {
            tally.groups.push(file);
        }
        let mut has_line = false;
        for at in different.iter().filter_map(|who| places.get(who)) {
            let line = &mut tally.lines[*at];
            line.files.push(file);
            line.in_group |= in_group;
            has_line = true;
        }
        if !has_line {
            tally.elsewhere.push(file);
        }
    }
    for line in &mut tally.lines {
        line.state = match line.files.len() {
            _ if settled.excused.contains(&line.who) => State::Excused,
            0 if asked.contains(&line.who) => State::Ask,
            0 => State::Out,
            1 => State::In,
            several => State::Several(several),
        };
    }
    tally
}

impl Tally {
    /// The pupils without a file, and without one that may be theirs.
    pub fn missing(&self) -> impl Iterator<Item = Who> {
        let missing = self.lines.iter().filter(|line| line.state == State::Out);
        missing.map(|line| line.who)
    }

    pub fn counts(&self) -> Counts {
        let count = |is: fn(State) -> bool| self.lines.iter().filter(|line| is(line.state)).count();
        Counts {
            all: count(|state| state != State::Excused),
            handed: count(|state| matches!(state, State::In | State::Several(_))),
            several: count(|state| matches!(state, State::Several(_))),
            ask: self.ask.len(),
            nobody: self.nobody.len(),
        }
    }
}

/// The class that most of the files named `names` are of, the first of `classes` among equals; `None` when
/// none is surely of one. The caller puts the class that was used last in front.
pub fn best_class(classes: &[Class], names: &[&str]) -> Option<ClassId> {
    let matcher = Matcher::new(&classes.iter().collect::<Vec<_>>());
    let mut counts = vec![0_usize; classes.len()];
    for name in names {
        // A name that is in two classes is a whole name all the same, and counts for both.
        let fit = matcher.file(name, None);
        let (Fit::Sure { who, .. }
        | Fit::Ask {
            who,
            why: Why::SameName,
        }) = fit
        else {
            continue;
        };
        for (class, count) in classes.iter().zip(&mut counts) {
            *count += usize::from(who.iter().any(|who| who.class == class.id));
        }
    }
    let most = counts.iter().copied().max().filter(|most| *most > 0)?;
    let at = counts.iter().position(|count| *count == most)?;
    Some(classes[at].id)
}

/// What is copied of a [`Tally`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Copied {
    /// Those who are missing with their numbers, in one line: `3 이바다, 7 최솔`.
    Line,
    /// Their numbers alone, for a room where others read: `3, 7`. One without a number is a `?`.
    Numbers,
    /// `O` and `X` below each other, to be put beside the list in a spreadsheet: a row for each number, and
    /// an empty one where nobody has it or the pupil is not waited for. `?` stands for one to ask.
    Column,
}

/// The text that is copied. Of several classes each has its name in front.
pub fn copied(roster: &Roster, tally: &Tally, what: Copied) -> String {
    let states = tally.lines.iter().map(|line| (line.who, line.state));
    let states: HashMap<Who, State> = states.collect();
    let mut classes: Vec<ClassId> = tally.lines.iter().map(|line| line.who.class).collect();
    classes.dedup();
    let is_one = classes.len() < 2;
    let mut text = String::new();
    for id in classes {
        let Some(class) = roster.classes.iter().find(|class| class.id == id) else {
            continue;
        };
        let state = |pupil: &Pupil| {
            let who = Who {
                class: id,
                pupil: pupil.id,
            };
            states.get(&who).copied()
        };
        let missing = class
            .pupils
            .iter()
            .filter(|pupil| state(pupil) == Some(State::Out));
        let (part, between) = match what {
            Copied::Line => (joined(missing.map(with_number)), ": "),
            Copied::Numbers => (joined(missing.map(number)), ": "),
            Copied::Column => (column(class, state), "\n"),
        };
        if is_one {
            return part;
        }
        if part.is_empty() {
            continue;
        }
        let before = if text.is_empty() { "" } else { "\n" };
        // Writing to a string does not fail.
        let _ = write!(text, "{before}{}{between}{part}", class.name);
    }
    text
}

fn joined(parts: impl Iterator<Item = String>) -> String {
    parts.collect::<Vec<_>>().join(", ")
}

fn with_number(pupil: &Pupil) -> String {
    match pupil.number {
        Some(number) => format!("{number} {}", pupil.name),
        None => pupil.name.clone(),
    }
}

fn number(pupil: &Pupil) -> String {
    let number = pupil.number.map(|number| number.to_string());
    number.unwrap_or_else(|| "?".to_owned())
}

/// A row for each number of the class up to the last, then those without one.
fn column(class: &Class, state: impl Fn(&Pupil) -> Option<State>) -> String {
    let mut rows: Vec<&str> = Vec::new();
    let mut last = 0;
    for pupil in &class.pupils {
        if let Some(number) = pupil.number {
            let between = number.saturating_sub(last).saturating_sub(1);
            if between < LONGEST_GAP {
                rows.extend((0..between).map(|_| ""));
            }
            last = number;
        }
        rows.push(match state(pupil) {
            Some(State::In | State::Several(_)) => "O",
            Some(State::Out) => "X",
            Some(State::Ask) => "?",
            Some(State::Excused) | None => "",
        });
    }
    rows.join("\n")
}
