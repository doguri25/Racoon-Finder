//! Personal data in a text: numbers of persons, phones, mails, cards, accounts, addresses, birthdays, and
//! the names of the pupils of the class lists.
//!
//! A [`Finder`] is built once for the lists and then looks through any number of texts. It tells where
//! something stands and how sure that is ([`Hit`]), and never what it says: no whole value leaves here in
//! a text, and [`masked`] is the only writing of one that is to be shown.
//!
//! Most numbers in the documents of a school are nobody's: dates, prices, numbers of letters. So each form
//! is checked as far as it can be (a day that exists, a sum that is right), and then the words near it
//! decide. What has nothing for it but its form is counted and not shown ([`Grade::Bare`]).
//!
//! There are two ways to look. [`Finder::find`] is for a person who wants to know what is in a file: too
//! many hits would only tire. [`Finder::to_hide`] is for what goes to an AI, where each miss gives a pupil
//! away and each hit too many comes back unharmed, so it looks much wider.
//!
//! Each form is looked for by going over the digits of the text once. There is no pattern here that could
//! take long for a text that was made to do so.

mod address;
mod birth;
mod digits;
mod hide;
mod number;
mod phone;
mod resident;
mod sensitive;
mod shown;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::ops::Range;

use crate::class::{Roster, Who};
use crate::fold::{Folded, Letter, STEP};
use crate::names::{Named, Names};
use crate::near::Near;

pub use shown::masked;

/// The fewest pupils that make a list of some names.
const LIST: usize = 3;
/// The fewest cells of a column without a head that say by their form what it is: phones that lost their
/// nought, and birthdays.
const PHONES: usize = 3;
const BIRTHS: usize = 5;

/// A day of the calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Day {
    pub year: i16,
    pub month: u8,
    pub day: u8,
}

/// How sure it is that something is what its [`Kind`] says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Grade {
    Sure,
    /// The person has to look.
    Ask,
    /// Most likely one of an office, or the school's own (`Roster::ours`).
    Office,
    /// It has the form and nothing else for it. It is counted, and not shown.
    Bare,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Resident,
    Foreigner,
    /// The number of a person whose end somebody covered. The birthday shows.
    ResidentMasked,
    Passport,
    Licence,
    Mobile,
    Phone,
    Email,
    Card,
    Account,
    Address,
    Birth,
    /// A pupil of the lists.
    Name(Who),
    /// So many different pupils in one text. It stands at the first of them and takes no room.
    List(usize),
    /// A word about health, trouble or money at home near a pupil's name.
    Sensitive,
    /// A name without the family name. Only [`Finder::to_hide`] tells it.
    GivenName,
    /// The number of a pupil in the class or school. Only [`Finder::to_hide`] tells it.
    SchoolNumber,
}

/// Something that was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub kind: Kind,
    pub grade: Grade,
    /// The bytes of the text that was given.
    pub at: Range<usize>,
}

/// How a text is made.
#[derive(Clone, Copy)]
pub enum Layout<'a> {
    /// Lines. Those with a tab are rows of a table all the same.
    Text,
    /// Rows are lines and cells are parted by tabs, so that a head stands for its column.
    Cells {
        /// Every piece of that sheet, in which the cells keep their places: the head of a hidden row may be
        /// in the piece that shows.
        heads: &'a [&'a str],
    },
}

/// Something that must not go out.
#[derive(Clone, PartialEq, Eq)]
pub struct ToHide {
    /// Of what is in several cells (`김` and `하늘`) the tabs are a part too. Who puts something in its
    /// place has to put them behind it, or the columns move.
    pub hit: Hit,
    /// What it comes back as when that is not what was written: a name that a line end cut in two.
    pub back: Option<String>,
}

/// Finds personal data. Built once for the class lists of the app.
pub struct Finder {
    names: Names,
    /// Phones, mails and addresses of the school, as they are compared.
    ours: HashSet<String>,
    /// Grade, room and number of the pupils.
    roll: HashSet<(u8, u8, u16)>,
    today: Day,
    no_check_since: Day,
}

/// Letters of a text that were found to be something.
struct Found {
    from: usize,
    to: usize,
    kind: Kind,
    grade: Grade,
}

/// Columns without a head whose cells tell what they are.
#[derive(Default)]
struct Columns {
    phones: HashSet<(usize, usize)>,
    births: HashSet<(usize, usize)>,
}

/// A text at work.
struct Look<'a> {
    near: Near,
    finder: &'a Finder,
    named: Vec<Named<'a>>,
    columns: Columns,
    /// Which letters are a part of something that was found.
    taken: Vec<bool>,
    found: Vec<Found>,
}

/// Each tells what begins at some digits. What comes first wins.
const FORMS: [fn(&Look<'_>, usize) -> Option<Found>; 8] = [
    resident::at,
    number::card,
    number::licence,
    number::passport,
    phone::at,
    number::account,
    birth::at,
    address::at,
];

impl Finder {
    /// `no_check_since`: who was born on this day or later may have a number whose last digit checks
    /// nothing (2020-10-01).
    pub fn new(roster: &Roster, today: Day, no_check_since: Day) -> Finder {
        let classes = roster.classes.iter();
        let roll = classes.flat_map(|class| {
            let class_of = class.grade.zip(class.room);
            let numbers = class.pupils.iter().filter_map(|pupil| pupil.number);
            numbers.filter_map(move |number| class_of.map(|(grade, room)| (grade, room, number)))
        });
        Finder {
            names: Names::of(roster),
            ours: roster
                .ours
                .iter()
                .map(|ours| compared(&Folded::word(ours).letters))
                .collect(),
            roll: roll.collect(),
            today,
            no_check_since,
        }
    }

    /// What is in `text`, in the order of its places and none over another. Joined letters are expected, as
    /// NFC has them. Nothing when `cancel` says that nobody waits any more.
    pub fn find(&self, text: &str, layout: Layout<'_>, cancel: &dyn Fn() -> bool) -> Vec<Hit> {
        let heads = match layout {
            Layout::Text => None,
            Layout::Cells { heads } => Some(heads),
        };
        let Some(mut look) = self.look(text, heads, false, cancel) else {
            return Vec::new();
        };
        sensitive::find(&mut look);
        let list = look.list();
        let found = look.found.iter().chain(&list);
        let hits = found.map(|found| look.hit(found));
        in_order(hits.collect())
    }

    /// The words about health, trouble and money in `text`, whether a name is near them or not.
    pub fn sensitive(&self, text: &str) -> Vec<Range<usize>> {
        let folded = Folded::word(text);
        let words = sensitive::words_of(&folded);
        words
            .iter()
            .map(|(from, to)| folded.place(*from, *to))
            .collect()
    }

    /// Looks through a text for all that has a form, and for the names.
    fn look(
        &self,
        text: &str,
        heads: Option<&[&str]>,
        is_wide: bool,
        cancel: &dyn Fn() -> bool,
    ) -> Option<Look<'_>> {
        let near = Near::of(text, heads, cancel)?;
        let named = self.names.find(&near, is_wide, cancel)?;
        let taken = vec![false; near.letters().len()];
        let mut look = Look {
            near,
            finder: self,
            named,
            columns: Columns::default(),
            taken,
            found: Vec::new(),
        };
        look.find_columns();
        look.find_forms(cancel)?;
        address::find_cells(&mut look);
        for at in 0..look.named.len() {
            let named = &look.named[at];
            let grade = if named.is_sure {
                Grade::Sure
            } else {
                Grade::Ask
            };
            look.take(Found {
                from: named.from,
                to: named.to,
                kind: Kind::Name(named.who),
                grade,
            });
        }
        (!cancel()).then_some(look)
    }
}

impl Look<'_> {
    /// Keeps `found`, unless a part of it is something else already.
    fn take(&mut self, mut found: Found) -> bool {
        let taken = &mut self.taken[found.from..found.to];
        if taken.contains(&true) {
            return false;
        }
        taken.fill(true);
        if self.is_ours(&found) {
            found.grade = Grade::Office;
        }
        self.found.push(found);
        true
    }

    fn is_ours(&self, found: &Found) -> bool {
        let ours = &self.finder.ours;
        if ours.is_empty() {
            return false;
        }
        let letters = &self.near.letters()[found.from..found.to];
        match found.kind {
            Kind::Email => ours.contains(&compared(letters)),
            Kind::Mobile | Kind::Phone => ours.contains(&phone::national(letters)),
            // One writes the province before it, another does not.
            Kind::Address => {
                let written = compared(letters);
                let is_long = |text: &str| text.chars().count() >= address::SHORTEST;
                let is_it = |ours: &String| {
                    is_long(ours)
                        && is_long(&written)
                        && (written.ends_with(&**ours) || ours.ends_with(&*written))
                };
                ours.iter().any(is_it)
            }
            _ => false,
        }
    }

    fn find_forms(&mut self, cancel: &dyn Fn() -> bool) -> Option<()> {
        for found in number::mails(&self.near) {
            self.take(found);
        }
        for form in FORMS {
            let (mut at, mut asked) = (0, 0);
            while let Some(run) = self.near.runs.get(at) {
                if at >= asked {
                    if cancel() {
                        return None;
                    }
                    asked = at + STEP;
                }
                at += 1;
                let begin = run.from;
                if self.taken[begin] {
                    continue;
                }
                let found = form(self, at - 1).filter(|found| self.is_one_number(found));
                if let Some(found) = found {
                    let to = found.to;
                    if self.take(found) {
                        at = at.max(self.near.runs.partition_point(|run| run.from < to));
                    }
                }
            }
        }
        Some(())
    }

    /// Digits with blanks between them are only one number when a dash or a word says so.
    fn is_one_number(&self, found: &Found) -> bool {
        let runs = &self.near.runs;
        let first = runs.partition_point(|run| run.to <= found.from);
        let mut within = runs[first..].iter().take_while(|run| run.from < found.to);
        !within.any(|run| run.is_spread)
            || self.near.letters()[found.from..found.to]
                .iter()
                .any(|letter| letter.c == '-')
            || !self.near.labels(found.from, found.to).is_empty()
    }

    /// Finds the columns without a head whose cells all look like the same thing.
    fn find_columns(&mut self) {
        let near = &self.near;
        let rows = self
            .named
            .iter()
            .filter_map(|named| near.part(named.from)?.row);
        let rows: HashSet<usize> = rows.collect();
        let mut phones = HashMap::new();
        let mut births = HashMap::new();
        for part in near.folded.parts.iter().filter(|part| part.row.is_some()) {
            let Some(run) = near.run_at(part.from) else {
                continue;
            };
            let Some(column) = near.column(*part) else {
                continue;
            };
            if phone::is_lost_cell(near, run, *part) {
                phones.entry(column).or_insert((0, *part)).0 += 1;
            } else if part.row.is_some_and(|row| rows.contains(&row))
                && birth::is_of_pupil(self, run, *part)
            {
                births.entry(column).or_insert((0, *part)).0 += 1;
            }
        }
        let enough = |columns: HashMap<(usize, usize), (usize, crate::fold::Part)>, most| {
            let columns = columns.into_iter().filter(|(_, (count, first))| {
                *count >= most && near.head(*first).is_none() && !near.is_lettered_above(*first)
            });
            columns.map(|(column, _)| column).collect()
        };
        self.columns = Columns {
            phones: enough(phones, PHONES),
            births: enough(births, BIRTHS),
        };
    }

    /// Whether the letters `from..to` stand in one of `columns`.
    fn is_in(&self, columns: &HashSet<(usize, usize)>, from: usize) -> bool {
        let column = || self.near.part(from).and_then(|part| self.near.column(part));
        !columns.is_empty() && column().is_some_and(|column| columns.contains(&column))
    }

    /// Whether a pupil is named between two places.
    fn has_pupil(&self, from: usize, to: usize) -> bool {
        let first = self.named.partition_point(|named| named.from < from);
        self.named.get(first).is_some_and(|named| named.to <= to)
    }

    /// The pupils that make a list, when they are enough.
    fn list(&self) -> Option<Found> {
        let sure = self.found.iter().filter_map(|found| match found.kind {
            Kind::Name(who) if found.grade == Grade::Sure => Some((found.from, who)),
            _ => None,
        });
        let first = sure.clone().map(|(from, _)| from).min()?;
        let pupils: HashSet<Who> = sure.map(|(_, who)| who).collect();
        (pupils.len() >= LIST).then_some(Found {
            from: first,
            to: first,
            kind: Kind::List(pupils.len()),
            grade: Grade::Sure,
        })
    }

    fn hit(&self, found: &Found) -> Hit {
        let at = self.near.folded.place(found.from, found.to);
        Hit {
            kind: found.kind,
            grade: found.grade,
            at: if found.from == found.to {
                at.start..at.start
            } else {
                at
            },
        }
    }
}

fn in_order(mut hits: Vec<Hit>) -> Vec<Hit> {
    hits.sort_by_key(|hit| (hit.at.start, hit.at.end));
    hits
}

/// A phone, a mail or an address as two writings of it are compared.
fn compared(letters: &[Letter]) -> String {
    let digits = phone::national(letters);
    if !digits.is_empty() {
        return digits;
    }
    if letters.iter().any(|letter| letter.c == '@') {
        return letters.iter().map(|letter| letter.c).collect();
    }
    let kept = letters.iter().filter(|letter| letter.c.is_alphanumeric());
    kept.map(|letter| letter.c).collect()
}

impl Day {
    /// The day, when there is one in the calendar.
    fn of(year: u16, month: u8, day: u8) -> Option<Day> {
        let is_leap =
            year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
        let last = match month {
            4 | 6 | 9 | 11 => 30,
            2 if is_leap => 29,
            2 => 28,
            1..=12 => 31,
            _ => return None,
        };
        (1..=last).contains(&day).then_some(Day {
            year: i16::try_from(year).ok()?,
            month,
            day,
        })
    }
}

/// Tells numbers of things, never a name or a number of somebody.
impl fmt::Debug for Finder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Finder")
            .field("names", &self.names.len())
            .field("ours", &self.ours.len())
            .field("today", &self.today)
            .finish_non_exhaustive()
    }
}

/// Tells how many texts there are, never what is in them.
impl fmt::Debug for Layout<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Layout::Text => f.write_str("Text"),
            Layout::Cells { heads } => f.debug_tuple("Cells").field(&heads.len()).finish(),
        }
    }
}

/// Tells where it stands, never what it comes back as.
impl fmt::Debug for ToHide {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToHide")
            .field("hit", &self.hit)
            .field("is_back", &self.back.is_some())
            .finish()
    }
}
