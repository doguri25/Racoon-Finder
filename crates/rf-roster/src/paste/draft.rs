//! From the rows to classes: which row is a pupil, and of which class.

use std::collections::{HashMap, HashSet};

use super::told::{self, Room, Told};
use super::value::{self, Named, School};
use super::{Draft, Drafts, LONGEST, NewPupil, Role, Row, Skipped, Table};
use crate::key::is_syllable;
use crate::words::WORDS;

/// The columns that are read, by their place.
struct Places {
    number: Option<usize>,
    name: Option<usize>,
    grade: Option<usize>,
    room: Option<usize>,
    school: Option<usize>,
    notes: Vec<usize>,
    /// Those that are not taken over. That a pupil has left is seen there too.
    others: Vec<usize>,
}

impl Places {
    fn of(roles: &[Role]) -> Places {
        let first = |role: Role| roles.iter().position(|other| *other == role);
        let all = |role: Role| {
            let same = roles.iter().enumerate();
            let same = same.filter(|(_, other)| **other == role);
            same.map(|(at, _)| at).collect()
        };
        Places {
            number: first(Role::Number),
            name: first(Role::Name),
            grade: first(Role::Grade),
            room: first(Role::Room),
            school: first(Role::SchoolNumber),
            notes: all(Role::Note),
            others: all(Role::None),
        }
    }
}

/// The cell at `at`, or nothing when there is no such column.
fn cell(cells: &[String], at: Option<usize>) -> &str {
    at.and_then(|at| cells.get(at)).map_or("", String::as_str)
}

/// What a row is.
enum Line {
    Pupil(Found),
    Title(Told),
    Other(Skipped),
}

struct Found {
    number: Option<u16>,
    school: Option<School>,
    named: Named,
    /// What stands in the place of a number of one who has none: `전출`.
    instead: String,
}

/// The heads that a row is below.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Heads {
    None,
    OfPupils,
    /// Those of a small table beside the list (`학년 반 담임`), whose rows are no pupils.
    OfOthers,
}

/// Reads the rows one after the other, as it depends on those above what a row is.
struct Reader<'a> {
    rows: &'a [Row],
    places: Places,
    has_pupils: bool,
    heads: Heads,
    /// Whether the row before this one was of heads.
    is_below_head: bool,
    /// Whether any heads have a word for the names, once it was asked. Without one all may be those of
    /// pupils.
    has_name_head: Option<bool>,
}

impl Reader<'_> {
    fn new(table: &Table) -> Reader<'_> {
        Reader {
            rows: &table.rows,
            places: Places::of(&table.roles),
            has_pupils: false,
            heads: Heads::None,
            is_below_head: false,
            has_name_head: None,
        }
    }

    /// The heads that the rows below `cells` go by, which are heads themselves.
    fn heads_of(&mut self, cells: &[String], is_second: bool) -> Heads {
        let has_name = |cells: &[String]| cells.iter().any(|cell| told::is_name_head(cell));
        // The second of two rows of heads goes with the first.
        if has_name(cells) || (is_second && self.heads == Heads::OfPupils) {
            return Heads::OfPupils;
        }
        let rows = self.rows;
        let is_named = |row: &Row| has_name(&row.cells) && told::is_head(&row.cells);
        let has_name_head = *self
            .has_name_head
            .get_or_insert_with(|| rows.iter().any(is_named));
        if has_name_head {
            Heads::OfOthers
        } else {
            Heads::OfPupils
        }
    }

    fn line(&mut self, cells: &[String]) -> Line {
        let is_head = told::is_head(cells);
        let is_second = std::mem::replace(&mut self.is_below_head, is_head);
        if is_head {
            self.heads = self.heads_of(cells, is_second);
            return Line::Other(Skipped::Head);
        }
        if self.heads == Heads::OfOthers {
            return if told::is_total(cells) {
                Line::Other(Skipped::Total)
            } else {
                self.without_pupil(cells)
            };
        }
        let of_number = cell(cells, self.places.number);
        let school = value::school(cell(cells, self.places.school), true);
        let number = value::number(of_number).or(school.map(|school| school.number));
        let of_name = cell(cells, self.places.name);
        let named = value::name(of_name).filter(|_| self.places.name.is_some());
        match (number, named) {
            (Some(_), Some(named)) => {
                self.has_pupils = true;
                Line::Pupil(Found {
                    number,
                    school,
                    named,
                    instead: String::new(),
                })
            }
            (Some(_), None) => self.without_name(cells, of_name),
            (None, named) => self.without_number(cells, named),
        }
    }

    fn without_name(&self, cells: &[String], of_name: &str) -> Line {
        if self.places.name.is_some() && value::is_nobody(of_name) {
            return Line::Other(Skipped::Empty);
        }
        if told::is_total(cells) {
            return Line::Other(Skipped::Total);
        }
        let told = told::told(&cells.join(" "));
        if told.is_list {
            return Line::Title(told);
        }
        Line::Other(Skipped::NoName)
    }

    fn without_number(&mut self, cells: &[String], named: Option<Named>) -> Line {
        if told::is_total(cells) {
            return Line::Other(Skipped::Total);
        }
        let is_below = self.has_pupils || self.heads != Heads::None;
        let has_numbers = self.places.number.is_some() || self.places.school.is_some();
        let of_number = match self.places.number {
            None => cell(cells, self.places.school),
            number => cell(cells, number),
        };
        let has_letters = of_number.contains(char::is_alphabetic);
        let is_instead = has_letters && value::is_nobody(of_number);
        let is_sure = named
            .as_ref()
            .is_some_and(|named| value::is_sure(&named.name));
        // Without a number it has to be a name for sure, or one from abroad. In a list without numbers
        // it may be any, but the first line of it, which may be a title, has fewer words than that.
        let is_pupil = named.as_ref().is_some_and(|named| {
            let is_abroad =
                named.name.split(' ').count() > 2 || !named.name.chars().any(is_syllable);
            // `달님반` below the pupils of another class.
            let is_class = |name: &str| !name.contains(' ') && told::told(name).is_class();
            is_sure
                || (is_abroad && (is_below || !has_numbers))
                || (is_below && !has_numbers && !is_class(&named.name))
        });
        if let Some(named) = named.filter(|_| is_pupil && (!has_letters || is_instead)) {
            self.has_pupils = true;
            let instead = if is_instead { of_number } else { "" };
            return Line::Pupil(Found {
                number: None,
                school: None,
                named,
                instead: instead.to_owned(),
            });
        }
        let line = self.without_pupil(cells);
        // A place that waits for a pupil, with the number that counts the whole list.
        let is_place = self.places.name.is_some()
            && value::is_nobody(cell(cells, self.places.name))
            && cells.iter().any(|cell| value::number(cell).is_some());
        match line {
            Line::Other(Skipped::NoName) if is_place => Line::Other(Skipped::Empty),
            line => line,
        }
    }

    /// A title, or a row that says nothing of a pupil.
    fn without_pupil(&self, cells: &[String]) -> Line {
        let told = told::told(&cells.join(" "));
        // Below the heads is no title that does not say that it is one.
        let is_above = !self.has_pupils && self.heads == Heads::None;
        if told.is_class() || told.is_list || is_above {
            return Line::Title(told);
        }
        Line::Other(Skipped::NoName)
    }
}

/// The class that the rows are of, as the titles and the columns tell it.
#[derive(Default)]
struct Now {
    /// From the titles.
    title: Told,
    /// Whether pupils came since the last one.
    has_pupils: bool,
    grade: Option<u8>,
    room: Option<Room>,
}

/// What tells one class of a paste from another.
#[derive(PartialEq, Eq, Hash)]
struct Key {
    year: Option<String>,
    grade: Option<u8>,
    room: Option<Room>,
    /// For a class that is neither.
    text: String,
}

impl Now {
    fn title(&mut self, told: Told) {
        let is_new = std::mem::take(&mut self.has_pupils);
        let old = std::mem::take(&mut self.title);
        let year = told.year.clone().or(old.year.clone());
        self.title = if told.is_class() {
            // `3학년` and, in the next line, `2반` are one.
            let is_part = !is_new && (told.grade.is_none() || told.room.is_none());
            Told {
                grade: told.grade.or(old.grade),
                room: told.room.clone().or(old.room.filter(|_| is_part)),
                year,
                ..told
            }
        } else if told.text.is_empty()
            || (!is_new && (old.is_class() || (old.is_list && !told.is_list)))
        {
            Told { year, ..old }
        } else if !is_new && !old.text.is_empty() && !told.is_list {
            // The first line says more than the second.
            Told { year, ..old }
        } else {
            Told { year, ..told }
        };
    }

    /// The class of a pupil, for the cells of its row.
    fn class(&mut self, cells: &[String], places: &Places, school: Option<School>) -> Told {
        self.has_pupils = true;
        // In merged cells the class is written once, and holds until the next one.
        let of_room = told::room(cell(cells, places.room));
        let grade = told::grade(cell(cells, places.grade)).or(of_room.grade);
        if let Some(grade) = grade {
            if self.grade != Some(grade) {
                self.room = None;
            }
            self.grade = Some(grade);
        }
        if let Some(room) = of_room.room {
            self.room = Some(room);
        }
        let (mut grade, mut room) = (self.grade, self.room.clone());
        if let Some(school) = school {
            grade = grade.or(school.grade);
            room = room.or(Some(Room::Number(school.room)));
        }
        if grade.is_none() && room.is_none() {
            return self.title.clone();
        }
        Told {
            year: self.title.year.clone(),
            grade: grade.or(self.title.grade),
            room: room.or_else(|| self.title.room.clone()),
            ..Told::default()
        }
    }
}

/// Says what each row is, and the name of the class that the titles above the first pupil tell.
pub(super) fn sort_out(table: &mut Table) {
    let mut reader = Reader::new(table);
    let mut now = Now::default();
    let rows = table.rows.iter();
    let skipped = rows.map(|row| match reader.line(&row.cells) {
        Line::Pupil(_) => None,
        Line::Title(told) => {
            // What comes below pupils is the title of another class.
            if !reader.has_pupils {
                now.title(told);
            }
            Some(Skipped::Title)
        }
        Line::Other(skipped) => Some(skipped),
    });
    let skipped: Vec<Option<Skipped>> = skipped.collect();
    for (row, skipped) in table.rows.iter_mut().zip(skipped) {
        row.skipped = skipped;
    }
    table.title = Some(now.title.name()).filter(|name| !name.is_empty());
}

pub(super) fn drafts(table: &Table) -> Drafts {
    let mut reader = Reader::new(table);
    let mut now = Now::default();
    let mut classes: Vec<Draft> = Vec::new();
    let mut by_key: HashMap<Key, usize> = HashMap::new();
    for row in &table.rows {
        let found = match reader.line(&row.cells) {
            Line::Pupil(found) => found,
            Line::Title(told) => {
                now.title(told);
                continue;
            }
            Line::Other(_) => continue,
        };
        let told = now.class(&row.cells, &reader.places, found.school);
        let key = Key {
            year: told.year.clone(),
            grade: told.grade,
            room: told.room.clone(),
            text: if told.is_class() {
                String::new()
            } else {
                told.text.clone()
            },
        };
        let at = *by_key.entry(key).or_insert_with(|| {
            classes.push(Draft {
                name: told.name(),
                grade: told.grade,
                room: match told.room {
                    Some(Room::Number(number)) => Some(number),
                    _ => None,
                },
                pupils: Vec::new(),
            });
            classes.len() - 1
        });
        if let Some(class) = classes.get_mut(at) {
            class.pupils.push(pupil(found, &row.cells, &reader.places));
        }
    }
    let mut numbers_made = false;
    for class in &mut classes {
        if class.pupils.iter().all(|pupil| pupil.number.is_none()) {
            numbers_made = true;
            // So many that there is no number for all are in no class, and the last ones stay without.
            for (number, pupil) in (1..=u16::MAX).zip(&mut class.pupils) {
                pupil.number = Some(number);
            }
        }
    }
    Drafts {
        twice: twice(&classes),
        classes,
        numbers_made,
    }
}

fn pupil(found: Found, cells: &[String], places: &Places) -> NewPupil {
    let Named {
        name,
        aside,
        behind,
    } = found.named;
    let notes = places.notes.iter().map(|at| cell(cells, Some(*at)));
    let notes: Vec<&str> = notes.chain([aside.as_str()]).collect();
    let words = [behind.as_str(), found.instead.as_str()];
    let left = |texts: &[&str]| texts.iter().any(|text| value::is_left(text));
    let others = places.others.iter().map(|at| cell(cells, Some(*at)));
    let has_left = left(&notes) || left(&words) || left(&others.collect::<Vec<_>>());
    let mut kept = note(&notes);
    if kept.is_empty() && has_left {
        kept = note(&words);
    }
    NewPupil {
        number: found.number,
        name,
        note: kept,
        left: has_left,
    }
}

/// The notes of a pupil in one line, without those that tell what no list keeps.
fn note(notes: &[&str]) -> String {
    let notes = notes.iter().filter(|note| !value::is_private_note(note));
    let words = notes.flat_map(|note| note.split_whitespace());
    // The sex, which stood in one cell with the note, is none.
    let words: Vec<&str> = words.skip_while(|word| WORDS.sex.contains(word)).collect();
    let note = words.join(" ");
    // Two that are nothing by themselves may be a phone side by side.
    if value::is_private_note(&note) {
        return String::new();
    }
    note.chars().take(LONGEST).collect()
}

/// The numbers that several pupils of a class have, each once.
fn twice(classes: &[Draft]) -> Vec<(usize, u16)> {
    let mut twice = Vec::new();
    for (at, class) in classes.iter().enumerate() {
        let (mut seen, mut told) = (HashSet::new(), HashSet::new());
        for number in class.pupils.iter().filter_map(|pupil| pupil.number) {
            if !seen.insert(number) && told.insert(number) {
                twice.push((at, number));
            }
        }
    }
    twice
}
