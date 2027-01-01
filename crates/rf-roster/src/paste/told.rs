//! What the rows around the pupils tell: the words over the columns, the class in a title, and sums.

use super::{Role, value};
use crate::key::key;
use crate::words::WORDS;

/// The longest text that is taken for a word over a column.
const LONGEST_HEAD: usize = 20;
/// The longest name that a title gives a class.
const LONGEST_TITLE: usize = 50;
/// The longest word for a room, as in `햇살반`.
const LONGEST_ROOM: usize = 10;

/// What the word over a column says of it, and how much it counts: of two the lower one.
pub(super) fn head(text: &str) -> Option<(Role, usize)> {
    // Most cells are numbers or nothing.
    if !text.contains(char::is_alphabetic) || text.chars().count() > LONGEST_HEAD {
        return None;
    }
    let all = value::bare(text);
    let has = |words: &[&str]| words.iter().any(|word| all.contains(word));
    if WORDS.private_all.contains(&*all) || has(&WORDS.private_in) {
        return Some((Role::Private, 0));
    }
    let plain: String = text.split(['(', '[', '<', '\n']).next().map(value::bare)?;
    let known = WORDS.heads.get(&*all).or_else(|| WORDS.heads.get(&*plain));
    match known {
        _ if has(&WORDS.other_in) => Some((Role::None, usize::MAX)),
        known => known.copied(),
    }
}

/// Whether `text` is a word over a column of names.
pub(super) fn is_name_head(text: &str) -> bool {
    head(text).is_some_and(|(role, _)| role == Role::Name)
}

/// Whether a row holds the words over the columns.
pub(super) fn is_head(cells: &[String]) -> bool {
    let (mut all, mut known, mut has_number, mut has_name) = (0, 0, false, false);
    let mut first = None;
    let mut is_mixed = false;
    for cell in cells.iter().filter(|cell| !cell.is_empty()) {
        all += 1;
        let Some((role, _)) = head(cell) else {
            continue;
        };
        known += 1;
        has_name |= role == Role::Name;
        has_number |= matches!(role, Role::Number | Role::SchoolNumber);
        is_mixed |= *first.get_or_insert(role) != role;
    }
    // One word for several columns may be an answer: `no`.
    (known == all && (has_name || has_number || known > 1))
        || (is_mixed && (has_name || has_number) && known > 1)
        // `이름` beside columns that have words nobody knows, like those of subjects.
        || (has_name && !cells.iter().any(|cell| value::number(cell).is_some()))
}

/// Whether a row is a sum (`계 30`, `남 15 여 15`) or tells of somebody who is no pupil (`담임 정다운`).
pub(super) fn is_total(cells: &[String]) -> bool {
    let runs = |text: &str| -> Vec<String> {
        let runs = text.split(|c: char| !c.is_alphabetic());
        runs.filter(|run| !run.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let first = cells.iter().flat_map(|cell| runs(cell)).next();
    if first.is_some_and(|first| WORDS.first.contains(&*first)) {
        return true;
    }
    // In each cell by itself, and without its spaces: `합 계`.
    let mut words = cells.iter().flat_map(|cell| runs(&key(cell))).peekable();
    words.peek().is_some() && words.all(|word| WORDS.totals.contains(&*word))
}

/// The room of a class: `2반`, or `햇살반`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Room {
    Number(u8),
    Word(String),
}

/// What a text says of a class.
#[derive(Clone, Default)]
pub(super) struct Told {
    pub(super) year: Option<String>,
    pub(super) grade: Option<u8>,
    pub(super) room: Option<Room>,
    /// The text itself, for a class that is no room of a grade.
    pub(super) text: String,
    /// Whether it calls itself a list.
    pub(super) is_list: bool,
}

impl Told {
    pub(super) fn is_class(&self) -> bool {
        self.grade.is_some() || self.room.is_some()
    }

    /// The name of the class, or nothing.
    pub(super) fn name(&self) -> String {
        if !self.is_class() {
            return self.text.clone();
        }
        let grade = self.grade.map(|grade| format!("{grade}{}", WORDS.grade));
        let room = self.room.as_ref().map(|room| match room {
            Room::Number(number) => format!("{number}{}", WORDS.room),
            Room::Word(word) => format!("{word}{}", WORDS.room),
        });
        let parts: Vec<String> = [self.year.clone(), grade, room]
            .into_iter()
            .flatten()
            .collect();
        parts.join(" ")
    }
}

/// What a title says of the class below it.
pub(super) fn told(text: &str) -> Told {
    // A name or a phone that got into a title is not to become the name of a class.
    if value::is_contact(text) {
        return Told::default();
    }
    let brackets = ['(', '[', '<', '\u{3010}'];
    let text = text.trim_start_matches(brackets);
    let text = text.split(brackets).next().unwrap_or_default();
    let words = text.split_whitespace().take_while(|word| {
        let word = word
            .split(|c: char| !c.is_alphabetic())
            .find(|run| !run.is_empty());
        word.is_none_or(|word| !WORDS.first.contains(word))
    });
    let words: Vec<&str> = words.collect();
    let text = words.join(" ");
    let grade = before(&text, WORDS.grade, value::MOST_GRADES);
    let room = before(&text, WORDS.room, value::MOST_ROOMS);
    let (dash_grade, dash_room) = words.iter().find_map(|word| dashed(word)).unzip();
    let room = room
        .map(Room::Number)
        .or_else(|| words.iter().find_map(|word| named_room(word)));
    let mut years = text.split(|c: char| !c.is_ascii_digit());
    let year = years.find(|run| run.len() == 4 && run.starts_with("20"));
    let is_list = words.iter().any(|word| without_list(word).1);
    Told {
        year: year.map(str::to_owned),
        grade: grade.or(dash_grade),
        room: room.or(dash_room.map(Room::Number)),
        text: plain_title(&words, is_list),
        is_list,
    }
}

/// The number that stands before `unit` in `text`.
fn before(text: &str, unit: &str, most: u32) -> Option<u8> {
    let mut parts: Vec<&str> = text.split(unit).collect();
    // What is behind the last one.
    parts.pop();
    parts.iter().find_map(|part| {
        let part = part.trim_end();
        let digits = part.strip_prefix(part.trim_end_matches(|c: char| c.is_ascii_digit()))?;
        let value: u32 = digits.parse().ok()?;
        let value = (1..=most).contains(&value).then_some(value)?;
        u8::try_from(value).ok()
    })
}

/// Grade and room as in `3-2`.
pub(super) fn dashed(word: &str) -> Option<(u8, u8)> {
    let word = word.strip_suffix(WORDS.room).unwrap_or(word);
    let (grade, room) = word.split_once('-')?;
    let part = |text: &str, most: u32| {
        let is_number = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
        let value: u32 = is_number.then(|| text.parse().ok()).flatten()?;
        let value = (1..=most).contains(&value).then_some(value)?;
        u8::try_from(value).ok()
    };
    Some((
        part(grade, value::MOST_GRADES)?,
        part(room, value::MOST_ROOMS)?,
    ))
}

/// A room that has a word for a name: `햇살반`, `3학년햇살반`.
fn named_room(word: &str) -> Option<Room> {
    let word = word.strip_suffix(WORDS.room)?;
    room_word(word.rsplit(WORDS.grade).next()?)
}

fn room_word(word: &str) -> Option<Room> {
    let is_one = !word.is_empty()
        && word.chars().count() <= LONGEST_ROOM
        && word.chars().all(char::is_alphabetic);
    is_one.then(|| Room::Word(word.to_owned()))
}

/// What a cell of a column of rooms says: `2`, `2반`, `3-2`, `햇살`, `햇살반`.
pub(super) fn room(text: &str) -> Told {
    if let Some(number) = value::number(text) {
        let number = u8::try_from(number).ok().map(Room::Number);
        return Told {
            room: number,
            ..Told::default()
        };
    }
    let mut told = told(text);
    told.room = told.room.or_else(|| room_word(text));
    told
}

/// What a cell of a column of grades says: `3`, `3학년`.
pub(super) fn grade(text: &str) -> Option<u8> {
    let number = text.strip_suffix(WORDS.grade).unwrap_or(text);
    let number = value::number(number)?;
    let is_one = u32::from(number) <= value::MOST_GRADES;
    is_one.then(|| u8::try_from(number).ok()).flatten()
}

/// A word without what a list calls itself (`명단`, `동아리명단`), and whether it had that.
fn without_list(word: &str) -> (&str, bool) {
    let word = word.trim_end_matches(|c: char| !c.is_alphanumeric());
    let mut ends = WORDS.list.iter();
    let rest = ends.find_map(|end| word.strip_suffix(end));
    (rest.unwrap_or(word), rest.is_some())
}

/// The words of a title as the name of a class, or nothing when they are more likely something else.
fn plain_title(words: &[&str], is_list: bool) -> String {
    let words = words.iter().map(|word| without_list(word).0);
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let text = words.join(" ");
    let text = text.trim_matches(|c: char| !c.is_alphanumeric());
    let is_title = text.contains(char::is_alphabetic)
        && text.chars().count() <= LONGEST_TITLE
        // A sentence is no title, and nobody's name becomes the name of a class.
        && (is_list || words.len() <= 3)
        && !value::is_surely_name(text);
    if is_title {
        text.to_owned()
    } else {
        String::new()
    }
}
