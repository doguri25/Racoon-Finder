//! What one cell says: a number, a school number, a name, or something that is nobody's business.

use unicode_normalization::char::is_combining_mark;

use super::LONGEST;
use crate::class::MOST_PUPILS;
use crate::key::{is_hangul, key, shown, unmarked};
use crate::letters::{LIKE_A_DOT, LIKE_A_HYPHEN};
use crate::words::WORDS;

/// How many digits beside a name are one of a phone, a birthday or a school number, and no mark of it.
const DIGITS: usize = 3;
/// The fewest digits of a phone, without the number of the region.
const PHONE: usize = 7;
/// The most signs between two groups of digits of one phone, without the spaces around them.
const SIGNS: usize = 2;

/// A number of a pupil: `15`, `015`, `15번`, `(15)`, `15.`, and `15.0` as a table of numbers writes it.
pub(super) fn number(text: &str) -> Option<u16> {
    let text = text.trim_matches(|c: char| !c.is_alphanumeric());
    let text = text.strip_suffix(WORDS.number).unwrap_or(text).trim_end();
    let value: u16 = whole(text)?.parse().ok()?;
    (1..=MOST_PUPILS)
        .contains(&usize::from(value))
        .then_some(value)
}

/// The digits of `text`, without the `.0` of a table of numbers; `None` when there is anything else.
fn whole(text: &str) -> Option<&str> {
    let digits = match text.split_once('.') {
        Some((digits, rest)) if rest.bytes().all(|byte| byte == b'0') => digits,
        Some(_) => return None,
        None => text,
    };
    let is_digits = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    is_digits.then_some(digits)
}

/// Grade, room and number in one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct School {
    pub(super) grade: Option<u8>,
    pub(super) room: u8,
    pub(super) number: u16,
}

/// A school number: `30215`, `3-2-15`, and with `all` also what might be something else: `3215`, `2-15`.
pub(super) fn school(text: &str, all: bool) -> Option<School> {
    let text = text.trim_matches(|c: char| !c.is_alphanumeric());
    let text = text.strip_suffix(WORDS.number).unwrap_or(text);
    let (grade, room, number) = if let Some(digits) = whole(text) {
        // Of digits alone, which a number of four or five always can be taken apart into.
        let number: u32 = digits.parse().ok()?;
        match digits.len() {
            5 => (Some(number / 10_000), number / 100 % 100, number % 100),
            4 if all => (Some(number / 1_000), number / 100 % 10, number % 100),
            _ => return None,
        }
    } else {
        let parts = text.split('-').map(|part| {
            let part = part.trim();
            let is_short = part.len() <= 2;
            is_short.then(|| whole(part)?.parse::<u32>().ok()).flatten()
        });
        let parts: Vec<u32> = parts.take(4).collect::<Option<_>>()?;
        match parts[..] {
            [grade, room, number] => (Some(grade), room, number),
            [room, number] if all => (None, room, number),
            _ => return None,
        }
    };
    let is_one = (1..=99).contains(&number)
        && (1..=MOST_ROOMS).contains(&room)
        && grade.is_none_or(|grade| (1..=MOST_GRADES).contains(&grade));
    let grade = match grade {
        Some(grade) => Some(u8::try_from(grade).ok()?),
        None => None,
    };
    is_one.then_some(School {
        grade,
        room: u8::try_from(room).ok()?,
        number: u16::try_from(number).ok()?,
    })
}

/// The highest grade: schools that count through from the first to the last year have twelve.
pub(super) const MOST_GRADES: u32 = 12;
/// The most rooms of a grade.
pub(super) const MOST_ROOMS: u32 = 50;

/// A name as it stood in a cell.
pub(super) struct Named {
    /// As [`shown`] writes it.
    pub(super) name: String,
    /// What was in brackets beside it.
    pub(super) aside: String,
    /// Words behind it that are no part of it, like the sex, or that the pupil has left.
    pub(super) behind: String,
}

/// The name in a cell, without what is often written beside it. `None` when the cell is none.
pub(super) fn name(text: &str) -> Option<Named> {
    let (outside, aside) = without_brackets(first_lines(text));
    // Cut at its first digit it would look like a name.
    if has_digit(text) && (is_place(&outside) || has_flat(&outside)) {
        return None;
    }
    let text = before_contact(&outside);
    let mut words: Vec<&str> = text.split_whitespace().collect();
    let mut behind = Vec::new();
    while let Some(last) = words.last() {
        let is_enough = words.len() > 2 || words.first().is_some_and(|word| letters(word) > 1);
        if words.len() > 1 && is_enough && is_behind(&bare(last)) {
            behind.extend(words.pop());
        } else {
            break;
        }
    }
    let name = shown(words.join(" ").trim_matches(|c: char| !c.is_alphanumeric()));
    (is_name(&name) && !is_known(&name)).then(|| Named {
        name,
        aside,
        behind: behind.join(" "),
    })
}

/// Whether `word` is one that is written behind a name.
pub(super) fn is_behind(word: &str) -> bool {
    WORDS.sex.contains(word) || WORDS.behind.contains(word)
}

/// A cell with a name over two lines is one name (`김`, `하늘`), but for a Latin one below or beside the
/// other (`김하늘/KIM HANEUL`).
fn first_lines(text: &str) -> &str {
    let Some((first, rest)) = text.split_once(['\n', '/']) else {
        return text;
    };
    let is_other = !rest.chars().any(crate::key::is_syllable);
    if is_other && letters(first) > 1 {
        first
    } else {
        text
    }
}

/// `text` without what is in brackets, and that.
fn without_brackets(text: &str) -> (String, String) {
    let (mut outside, mut inside) = (String::new(), String::new());
    let mut is_inside = false;
    for c in text.chars() {
        match c {
            '(' | '[' | '<' | '{' | '\u{3010}' => {
                is_inside = true;
                outside.push(' ');
                inside.push(' ');
            }
            ')' | ']' | '>' | '}' | '\u{3011}' => is_inside = false,
            _ if is_inside => inside.push(c),
            _ => outside.push(c),
        }
    }
    (outside, inside.trim().to_owned())
}

/// What stands before a phone, a birthday or an address of mail that somebody wrote beside a name.
fn before_contact(text: &str) -> &str {
    let text = match text.split_once('@') {
        Some((before, _)) => before.trim_end_matches(|c: char| c.is_ascii() && c != ' '),
        None => text,
    };
    let is_digit = |c: char| c.is_ascii_digit();
    if text.chars().filter(|c| is_digit(*c)).count() < DIGITS {
        return text;
    }
    text.split(is_digit).next().unwrap_or_default()
}

/// Whether `name` has the form of a name: letters, with no more signs and words than names have.
fn is_name(name: &str) -> bool {
    let has_hangul = name.chars().any(crate::key::is_syllable);
    let is_sign = |c: char| matches!(c, ' ' | '-' | '\'' | '\u{2019}' | '.' | '\u{B7}');
    let is_usual = |c: char| {
        c.is_alphanumeric() || is_sign(c) || is_combining_mark(c) || (c == ',' && !has_hangul)
    };
    let bare = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let marks = name.len() - bare.len();
    let words = name.split(' ').count();
    // A sentence has more words than a name, or longer ones.
    let is_short = match words {
        0..=3 => true,
        4..=5 if has_hangul => letters(name) <= 10,
        _ => words <= 6 && !has_hangul,
    };
    letters(name) >= 2
        && marks < DIGITS
        && is_short
        && name.chars().count() <= LONGEST
        && !bare.contains(|c: char| c.is_numeric())
        && name.chars().all(is_usual)
}

fn has_digit(text: &str) -> bool {
    text.contains(|c: char| c.is_ascii_digit())
}

/// How many letters `text` has.
fn letters(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphabetic()).count()
}

/// Whether `text` is one of the words that stand around the pupils of a list.
fn is_known(text: &str) -> bool {
    let bare = bare(text);
    let word = bare.as_str();
    WORDS.heads.contains_key(word)
        || WORDS.private_all.contains(word)
        || is_behind(word)
        || WORDS.nobody.contains(word)
        || WORDS.list.iter().any(|list| word.ends_with(list))
}

/// Whether the cell is a Korean name and hardly anything else. Most of a list are, and the others (names
/// from abroad) are known by their column.
pub(super) fn is_surely_name(text: &str) -> bool {
    name(text).is_some_and(|named| is_sure(&named.name))
}

/// The same of a name that was read already.
pub(super) fn is_sure(name: &str) -> bool {
    let name = unmarked(name).unwrap_or(name);
    let syllables = name.chars().count();
    is_hangul(name)
        && (2..=5).contains(&syllables)
        && !WORDS.totals.contains(name)
        && !WORDS.first.contains(name)
        && !WORDS.common.contains(name)
        // `이반` is a name, and `햇살반` a class.
        && (syllables == 2 || !name.ends_with(WORDS.room))
        && !name.ends_with(WORDS.grade)
}

/// Whether a name in letters that have capitals is written as one: a few words, and each begins with one.
pub(super) fn is_capital(name: &str) -> bool {
    let words = || name.split(' ');
    (2..=4).contains(&words().count())
        && words().all(|word| word.starts_with(char::is_uppercase))
        && !name.contains(char::is_numeric)
}

/// Whether what stands in the place of a name says that there is no pupil.
pub(super) fn is_nobody(text: &str) -> bool {
    let bare = bare(text);
    bare.is_empty() || WORDS.nobody.contains(&*bare) || is_behind(&bare) || is_left(&bare)
}

/// Whether a note says that the pupil has left the class.
pub(super) fn is_left(note: &str) -> bool {
    let mut note = bare(note);
    if !WORDS.left.iter().any(|word| note.contains(word)) {
        return false;
    }
    for word in &WORDS.but {
        note = note.replace(word, "");
    }
    WORDS.left.iter().any(|word| note.contains(word))
}

/// `text` as words are compared with those of the files: [`key`], and letters and digits alone.
pub(super) fn bare(text: &str) -> String {
    let mut bare = key(text);
    bare.retain(char::is_alphanumeric);
    bare
}

/// Whether `text` has a phone, a mail, the number of a person or an account, or an address in it.
pub(super) fn is_contact(text: &str) -> bool {
    text.contains('@')
        || is_address(text)
        || clusters(text).iter().any(Cluster::is_number_of_someone)
}

/// Whether `text` is a day and nothing else, as in a column of birthdays.
pub(super) fn is_day(text: &str) -> bool {
    if !has_digit(text) {
        return false;
    }
    // `2018년 3월 5일` is `2018. 3. 5.`.
    let units = WORDS.day.iter();
    let text = units.fold(text.to_owned(), |text, unit| text.replace(unit, "."));
    match &clusters(&text)[..] {
        [cluster] => letters(&text) == 0 && (cluster.is_day() || cluster.is_short_day()),
        _ => false,
    }
}

/// Whether a note tells a birthday, or any other thing that no list keeps.
pub(super) fn is_private_note(text: &str) -> bool {
    let key = key(text);
    let words = || {
        let words = text.split(|c: char| !c.is_alphanumeric() && c != '.');
        words.filter(|word| !word.is_empty())
    };
    let is_birthday = |word: &str| has_digit(word) && word.ends_with(WORDS.born);
    is_contact(text)
        // A column of days or numbers that somebody took for the notes.
        || is_day(text)
        || (letters(text) == 0 && text.bytes().filter(u8::is_ascii_digit).count() >= 5)
        || (has_digit(text) && WORDS.private_in.iter().any(|word| key.contains(word)))
        || words().any(is_birthday)
        // `3월 5일 생`
        || words().zip(words().skip(1)).any(|(day, word)| has_digit(day) && word == WORDS.born)
        || has_house(text)
}

fn is_address(text: &str) -> bool {
    has_digit(text) && (is_place(text) || has_flat(text))
}

/// Whether two words side by side end as the parts of an address do.
fn is_place(text: &str) -> bool {
    let ends = |word: &str, with: &[&str]| {
        let word = word.trim_matches(|c: char| !c.is_alphabetic());
        letters(word) > 1 && with.iter().any(|end| word.ends_with(end))
    };
    let words = text.split_whitespace();
    let next = text.split_whitespace().skip(1);
    words
        .zip(next)
        .any(|(one, two)| ends(one, &WORDS.wide) && ends(two, &WORDS.narrow))
}

/// Whether a flat and its house are in `text`: `101동 1202호`, `나동 102호`, but not `활동 2호`.
fn has_flat(text: &str) -> bool {
    let bare = bare(text);
    let parts = || bare.split(WORDS.house);
    parts().zip(parts().skip(1)).any(|(house, behind)| {
        let unit = behind.trim_start_matches(|c: char| c.is_ascii_digit());
        let digits = behind.len() - unit.len();
        let has_number = house.ends_with(|c: char| c.is_ascii_digit());
        digits > if has_number { 0 } else { 2 } && unit.starts_with(WORDS.flat)
    })
}

/// Whether a road and the number of a house are in `text`: `다라로 12-3`. This is for notes alone, as a name
/// may end like a road and have a mark behind it (`김한길 2`).
fn has_house(text: &str) -> bool {
    let is_number = |c: char| c.is_ascii_digit() || c == '-';
    let is_road =
        |word: &str| letters(word) > 1 && WORDS.road.iter().any(|end| word.ends_with(end));
    let words = || {
        let words = text.split(|c: char| c.is_whitespace() || matches!(c, ',' | '(' | ')'));
        words.filter(|word| !word.is_empty())
    };
    let is_whole = |word: &str| {
        let road = word.trim_end_matches(is_number);
        road.len() < word.len() && is_road(road)
    };
    let is_parted = |(road, house): (&str, &str)| is_road(road) && house.chars().all(is_number);
    words().any(is_whole) || words().zip(words().skip(1)).any(is_parted)
}

/// Groups of digits with only a few signs between them: a phone, a day, an account.
struct Cluster {
    groups: Vec<String>,
}

impl Cluster {
    fn is_number_of_someone(&self) -> bool {
        self.groups.iter().map(String::len).sum::<usize>() >= PHONE
            && !self.is_day()
            && !self.is_days()
    }

    /// Days alone, as from one to another: `2027.3.2. - 3.5.`, and perhaps the number that is next
    /// (`2027.3.2. 3학년`).
    fn is_days(&self) -> bool {
        let mut rest = &self.groups[..];
        loop {
            rest = match rest {
                [] => return true,
                [last] => return last.len() <= 2,
                [year, month, day, rest @ ..] if is_year(year) && is_date(month, day) => rest,
                [month, day, rest @ ..] if is_date(month, day) => rest,
                _ => return false,
            };
        }
    }

    /// `2027.03.02`, `2027-3-2`, `20270302`.
    fn is_day(&self) -> bool {
        match &self.groups[..] {
            [year, month, day] => is_year(year) && is_date(month, day),
            [all] if all.len() == 8 => {
                let year: String = all.chars().take(4).collect();
                let month: String = all.chars().skip(4).take(2).collect();
                let day: String = all.chars().skip(6).collect();
                is_year(&year) && is_date(&month, &day)
            }
            _ => false,
        }
    }

    /// `18.04.06`, `180406`.
    fn is_short_day(&self) -> bool {
        match &self.groups[..] {
            [year, month, day] => year.len() == 2 && is_date(month, day),
            [all] if all.len() == 6 => {
                let month: String = all.chars().skip(2).take(2).collect();
                let day: String = all.chars().skip(4).collect();
                is_date(&month, &day)
            }
            _ => false,
        }
    }
}

fn is_year(digits: &str) -> bool {
    digits.len() == 4 && (digits.starts_with("19") || digits.starts_with("20"))
}

fn is_date(month: &str, day: &str) -> bool {
    let is_within = |digits: &str, most: u8| {
        let value = digits.parse::<u8>();
        digits.len() <= 2 && value.is_ok_and(|value| (1..=most).contains(&value))
    };
    is_within(month, 12) && is_within(day, 31)
}

/// The clusters of `text`. A star counts as a digit that somebody covered.
fn clusters(text: &str) -> Vec<Cluster> {
    let mut clusters: Vec<Cluster> = Vec::new();
    // How many signs came since the last digit; when they are too many the next one begins a cluster.
    let mut signs = SIGNS + 1;
    let mut is_in_group = false;
    for c in text.chars() {
        let goes_on = signs <= SIGNS;
        if c.is_ascii_digit() || (c == '*' && goes_on) {
            match clusters.last_mut().filter(|_| goes_on) {
                Some(cluster) => match cluster.groups.last_mut().filter(|_| is_in_group) {
                    Some(group) => group.push(c),
                    None => cluster.groups.push(String::from(c)),
                },
                None => clusters.push(Cluster {
                    groups: vec![String::from(c)],
                }),
            }
            signs = 0;
            is_in_group = true;
            continue;
        }
        is_in_group = false;
        let group = clusters.last().and_then(|cluster| cluster.groups.last());
        let is_between = match c {
            // However many, as in `010  -  0000`.
            ' ' => continue,
            // Mostly it stands between two days, or two years.
            '~' => group.is_some_and(|group| group.len() > 2 && !is_year(group)),
            _ => is_between_digits(c),
        };
        signs = if is_between { signs + 1 } else { SIGNS + 1 };
    }
    clusters
}

/// Whether `c` stands between the parts of a phone: a dot, a bracket, or what looks like a hyphen. Word
/// processors write other ones than keyboards, and a Korean keyboard has a letter that looks like one
/// where the hyphen is, and another that looks like a dot.
fn is_between_digits(c: char) -> bool {
    matches!(
        c,
        '-' | '_' | '.' | '/' | '(' | ')' | '\u{B7}' | '\u{2022}' | '\u{2010}'
            ..='\u{2015}'
                | '\u{2212}'
                | '\u{2500}'
                | '\u{30FB}'
                | '\u{30FC}'
                | LIKE_A_HYPHEN
                | LIKE_A_DOT
    )
}
