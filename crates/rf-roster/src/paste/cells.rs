//! From a text to cells: the cells of a table, and those that somebody put into one line.

use std::collections::HashSet;

use super::{Role, told, value};
use crate::key::{is_family, is_hangul, is_syllable, tidy};
use crate::words::WORDS;

/// The cells of `text`, which `between` stands between in a line. A cell in quotes may hold line ends,
/// and `""` for a quote, as spreadsheets write it.
pub(super) fn split(text: &str, between: char) -> Vec<Vec<String>> {
    let mut rows = vec![Vec::new()];
    let mut rest = text;
    // Where a search for the end of quotes went in vain, no other is made: one for each of many quotes
    // would take the square of the text.
    let mut in_vain = text.len() + 1;
    while !rest.is_empty() {
        let found = if rest.len() <= in_vain {
            quoted(rest, between)
        } else {
            None
        };
        let (cell, after) = match found {
            Some(Ok((cell, after))) => (cell, after),
            other => {
                if let Some(Err(searched)) = other {
                    in_vain = searched;
                }
                let end = |c: char| c == between || c == '\n' || c == '\r';
                let cell = rest.split(end).next().unwrap_or_default();
                let after = rest.strip_prefix(cell).unwrap_or_default();
                (cell.to_owned(), after)
            }
        };
        if let Some(row) = rows.last_mut() {
            row.push(cell);
        }
        rest = if let Some(next) = after.strip_prefix(between) {
            if next.is_empty() || next.starts_with(['\n', '\r']) {
                // The empty cell at the end of a line.
                if let Some(row) = rows.last_mut() {
                    row.push(String::new());
                }
                line_end(next)
                    .inspect(|_| rows.push(Vec::new()))
                    .unwrap_or(next)
            } else {
                next
            }
        } else {
            rows.push(Vec::new());
            line_end(after).unwrap_or_default()
        };
    }
    // The line behind the last line end.
    if rows.last().is_some_and(Vec::is_empty) {
        rows.pop();
    }
    rows
}

/// What is behind the line end that `text` begins with.
fn line_end(text: &str) -> Option<&str> {
    let ends = ["\r\n", "\n", "\r"];
    ends.iter().find_map(|end| text.strip_prefix(end))
}

/// The cell in quotes that `text` begins with and what is behind it. `None` when it begins with none, and
/// how much was left of the text where the search ended when the quotes are not those of a cell: when
/// they have no end, or one that is followed by more.
fn quoted(text: &str, between: char) -> Option<Result<(String, &str), usize>> {
    let mut rest = text.strip_prefix('"')?;
    let mut cell = String::new();
    loop {
        let Some((part, after)) = rest.split_once('"') else {
            return Some(Err(0));
        };
        cell.push_str(part);
        if let Some(more) = after.strip_prefix('"') {
            cell.push('"');
            rest = more;
        } else if after.is_empty() || after.starts_with([between, '\n', '\r']) {
            return Some(Ok((cell, after)));
        } else {
            return Some(Err(after.len() + 1));
        }
    }
}

/// The sign between the cells of a text without tabs: that of a CSV file, or of a table in Markdown.
/// `None` when it stands between names in a line, which are a list and no row.
pub(super) fn between(text: &str) -> Option<char> {
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    [',', ';', '|'].into_iter().find(|sign| {
        let with: Vec<&&str> = lines.iter().filter(|line| line.contains(*sign)).collect();
        with.len() * 2 >= lines.len()
            && !with.is_empty()
            && !with.iter().all(|line| pupils_of(line).is_some())
    })
}

/// The lines of a text without columns, each pupil in one of its own: a line may hold several
/// (`김하늘, 이바다`, `1.김하늘 2.이바다`), and the class they are of before them.
pub(super) fn one_a_line(lines: Vec<String>) -> Vec<String> {
    let several: Vec<Option<Vec<String>>> = lines.iter().map(|line| pupils_of(line)).collect();
    let filled = lines.iter().filter(|line| !line.is_empty()).count();
    // A single line of that kind among others is a title, or a group somewhere in a text.
    if several.iter().flatten().count() * 2 < filled {
        return lines;
    }
    let lines = lines.into_iter().zip(several);
    lines
        .flat_map(|(line, several)| several.unwrap_or_else(|| vec![line]))
        .collect()
}

/// Whether a line of names is below one of numbers (`1 2 3`), a table on its side.
pub(super) fn has_names_below_numbers(lines: &[String]) -> bool {
    let is_numbers = |line: &str| {
        let words = || line.split_whitespace();
        words().count() > 1 && words().all(|word| value::number(word).is_some())
    };
    let pairs = lines.iter().zip(lines.iter().skip(1));
    pairs
        .into_iter()
        .any(|(above, below)| is_numbers(above) && by_spaces(below, 2).is_some())
}

/// The lines with the number first, where nearly all have it behind the name: `김하늘 1번`, `김하늘(1)`.
/// Of a few it may be a mark that tells two of one name apart.
pub(super) fn number_first(lines: Vec<String>) -> Vec<String> {
    let turned: Vec<Option<String>> = lines.iter().map(|line| turned(line)).collect();
    let count = turned.iter().flatten().count();
    if count == 0 {
        return lines;
    }
    // Titles have none, and there is one for each class.
    let others = lines.iter().zip(&turned);
    let others = others.filter(|(line, turned)| {
        turned.is_none() && !line.is_empty() && !told::told(line).is_class()
    });
    if count < others.count() * 4 {
        return lines;
    }
    let lines = lines.into_iter().zip(turned);
    lines.map(|(line, turned)| turned.unwrap_or(line)).collect()
}

fn turned(line: &str) -> Option<String> {
    let before = line
        .strip_suffix(WORDS.number)
        .or_else(|| line.strip_suffix(')'))?;
    let name = before.trim_end_matches(|c: char| c.is_ascii_digit());
    let number = value::number(before.strip_prefix(name)?)?;
    let name = name.strip_suffix('(').unwrap_or(name).trim_end();
    value::is_surely_name(name).then(|| format!("{number} {name}"))
}

/// The pupils of a line that holds several, below the class that stands before them.
fn pupils_of(line: &str) -> Option<Vec<String>> {
    // `1모둠: 김하늘, 이바다`, `3-1: 김하늘, 이바다`. What is before the colon is no pupil.
    let labelled = line.split_once(':').filter(|(label, _)| {
        let has_word = label.contains(char::is_alphabetic) || told::dashed(label.trim()).is_some();
        has_word && !told::is_total(&[(*label).to_owned()])
    });
    let (line, fewest) = labelled.map_or((line, 4), |(_, names)| (names, 2));
    let mut pupils = in_signs(line)
        .or_else(|| by_number(line))
        .or_else(|| by_spaces(line, fewest))?;
    // `3학년 2반: 김하늘, 이바다` is a title and its pupils. A group is a part of a class, and its word would
    // make a class of it.
    if let Some((label, _)) = labelled.filter(|(label, _)| told::told(label).is_class()) {
        pupils.insert(0, label.trim().to_owned());
    }
    Some(pupils)
}

/// `김하늘, 이바다`, `1 김하늘 / 2 이바다`.
fn in_signs(line: &str) -> Option<Vec<String>> {
    let is_sign = |c: char| {
        // The last one is a letter that many keyboards give for a dot.
        matches!(c, ',' | ';' | '|' | '/' | '\u{3001}' | '\u{B7}') || u32::from(c) == 0x318D
    };
    if !line.contains(is_sign) {
        return None;
    }
    let parts = line
        .split(is_sign)
        .map(str::trim)
        .filter(|part| !part.is_empty());
    let parts: Vec<String> = parts.map(str::to_owned).collect();
    let is_pupil = |part: &String| {
        value::name(part).is_some() || entry(part).is_some_and(|entry| !entry.name.is_empty())
    };
    let is_sure = |part: &&String| {
        value::is_surely_name(part)
            || entry(part).is_some_and(|entry| value::is_surely_name(&entry.name))
    };
    let sure = parts.iter().filter(is_sure).count();
    (!parts.is_empty() && parts.iter().all(is_pupil) && sure * 5 >= parts.len() * 3)
        .then_some(parts)
}

/// `1.김하늘 2.이바다`, `1 김하늘 2 이바다`.
fn by_number(line: &str) -> Option<Vec<String>> {
    let mut parts: Vec<String> = Vec::new();
    let mut is_named = true;
    for word in line.split_whitespace() {
        let has_number = word.trim_start_matches(|c: char| !c.is_alphanumeric());
        let has_number = has_number.starts_with(|c: char| c.is_ascii_digit());
        match parts.last_mut() {
            Some(part) if !(has_number && is_named) => {
                part.push(' ');
                part.push_str(word);
            }
            _ if !has_number => return None,
            _ => {
                parts.push(word.to_owned());
                is_named = false;
            }
        }
        is_named |= match entry(word) {
            Some(entry) => !entry.name.is_empty(),
            None => word.starts_with(char::is_alphabetic),
        };
    }
    let is_pupil =
        |part: &String| entry(part).is_some_and(|entry| value::is_surely_name(&entry.name));
    (parts.len() > 1 && parts.iter().all(is_pupil)).then_some(parts)
}

/// `김하늘 이바다 최솔 한별`. Not fewer than `fewest`, as a title has words of that length too.
fn by_spaces(line: &str, fewest: usize) -> Option<Vec<String>> {
    let words = || line.split_whitespace();
    let is_one = |word: &str| word.chars().count() <= 4 && value::is_surely_name(word);
    (words().take(fewest).count() == fewest && words().all(is_one))
        .then(|| words().map(str::to_owned).collect())
}

/// A cell with numbers, a name and perhaps more in it.
pub(super) struct Entry {
    /// Number, or grade, room and number, each as it was written.
    pub(super) numbers: Vec<String>,
    pub(super) name: String,
    pub(super) rest: String,
}

/// The most numbers before a name: grade, room and number.
const NUMBERS: usize = 3;

/// The parts of `1. 김하늘`, `1번 김하늘 남`, `3학년 2반 15번 김하늘`, `3-2-15 김하늘`. `None` for a text that does
/// not begin with a number, or goes on with something that is no word.
pub(super) fn entry(text: &str) -> Option<Entry> {
    entry_in(text, Form::default())
}

/// [`entry`] of a line in a list that has the form `form`.
fn entry_in(text: &str, form: Form) -> Option<Entry> {
    front_numbers(text).map(|(numbers, rest)| Entry::new(numbers, rest, form))
}

impl Entry {
    fn new(numbers: Vec<String>, behind: &str, form: Form) -> Entry {
        let (name, rest) = front_name(behind, form);
        Entry {
            numbers,
            name,
            rest,
        }
    }
}

/// The numbers that `text` begins with, and the words behind them.
fn front_numbers(text: &str) -> Option<(Vec<String>, &str)> {
    let mut numbers = Vec::new();
    let mut rest = text;
    while numbers.len() < NUMBERS {
        let Some((number, after)) = front_number(rest) else {
            break;
        };
        numbers.push(number);
        rest = after;
    }
    let rest = rest.trim_start_matches(|c: char| !c.is_alphanumeric());
    let is_entry = !numbers.is_empty() && !rest.starts_with(|c: char| !c.is_alphabetic());
    is_entry.then_some((numbers, rest))
}

/// The number that `text` begins with, and what is behind it and its signs.
fn front_number(text: &str) -> Option<(String, &str)> {
    let text = text.trim_start_matches(|c: char| !c.is_alphanumeric());
    let run = |is_part: fn(char) -> bool| -> String {
        text.chars().take_while(|c| is_part(*c)).collect()
    };
    let joined = run(|c| c.is_ascii_digit() || c == '-');
    let joined = joined.trim_end_matches('-');
    if value::school(joined, false).is_some() || told::dashed(joined).is_some() {
        return Some((joined.to_owned(), text.strip_prefix(joined)?));
    }
    let digits = run(|c| c.is_ascii_digit());
    value::number(&digits)?;
    let after = text.strip_prefix(digits.as_str())?;
    let units = [WORDS.grade, WORDS.room, WORDS.number];
    for unit in units {
        if let Some(after) = after.strip_prefix(unit) {
            return Some((format!("{digits}{unit}"), after));
        }
        // `3 학년`, but not the name in `1 반하늘`.
        let spaced = after.trim_start().strip_prefix(unit);
        if let Some(after) = spaced.filter(|after| !after.starts_with(char::is_alphanumeric)) {
            return Some((format!("{digits}{unit}"), after));
        }
    }
    // A phone goes on with digits behind a sign.
    let signs = after.chars().take_while(|c| !c.is_alphanumeric());
    let next = after.chars().find(|c| c.is_alphanumeric());
    let is_phone =
        next.is_some_and(|c| c.is_ascii_digit()) && !signs.into_iter().any(char::is_whitespace);
    (!is_phone).then_some((digits, after))
}

/// What the lines of a list have around the names. One line alone does not tell it.
#[derive(Clone, Copy, Default)]
struct Form {
    /// The sex is before the name: `1 남 최솔`. In one line `남` may be the family name.
    is_sex_first: bool,
    /// How many words are between the name and the sex: one in `1 김하늘 가나초 남`. In one line they may be of
    /// the name: `1 하늘 존 스미스 남`.
    between: usize,
}

/// The most words between a name and the sex.
const BETWEEN: usize = 3;

impl Form {
    /// The form of a list, for what is behind the numbers of its lines.
    fn of<'a>(lines: impl Iterator<Item = &'a str>) -> Form {
        let (mut all, mut sex_first, mut with_sex) = (0, 0, 0);
        let mut has_name_behind = false;
        let mut names = <[HashSet<String>; BETWEEN]>::default();
        for line in lines.filter(|line| !line.is_empty()) {
            // More words are of no use here.
            let words: Vec<&str> = line.split_whitespace().take(MOST_WORDS + 1).collect();
            all += 1;
            if let Some(behind) = behind_sex(&words) {
                // `2 남 바다 여` has the sex at its end, and a family name here.
                sex_first += usize::from(!behind.iter().any(|word| WORDS.sex.contains(word)));
                has_name_behind |= whole_name(behind).is_some();
            }
            let Some(sex) = sex_behind(&words) else {
                continue;
            };
            with_sex += 1;
            if let Some((name, taken)) = whole_name(&words)
                && let Some(between) = sex.checked_sub(taken + 1)
                && let Some(names) = names.get_mut(between)
            {
                names.insert(name);
            }
        }
        let is_usual = |names: &HashSet<String>| names.len() > 1 && names.len() * 2 >= with_sex;
        Form {
            // `1 남 바다`, `2 여 솔` may be family names.
            is_sex_first: all > 1 && has_name_behind && sex_first * 5 >= all * 4,
            between: names.iter().position(is_usual).map_or(0, |at| at + 1),
        }
    }
}

/// The most words of a name before the sex.
const MOST_WORDS: usize = 4;

/// The words behind a sex that stands before them.
fn behind_sex<'a, 'b>(words: &'a [&'b str]) -> Option<&'a [&'b str]> {
    let (first, behind) = words.split_first()?;
    (!behind.is_empty() && WORDS.sex.contains(first)).then_some(behind)
}

/// A Korean name that `words` begin with and that is whole without those behind it, and how many they are. It
/// is none when it may be the first part of a name from abroad (`응우옌 티 바다`).
fn whole_name(words: &[&str]) -> Option<(String, usize)> {
    let taken = front_words(words);
    let name: String = words.iter().take(taken).copied().collect();
    let mut families = WORDS.families.iter().chain(&WORDS.family);
    let is_whole = name.chars().count() > 2
        && value::is_surely_name(&name)
        && families.any(|family| name.starts_with(family));
    is_whole.then_some((name, taken))
}

/// Where the sex is, when there are only words before it.
fn sex_behind(words: &[&str]) -> Option<usize> {
    let is_word = |word: &&str| is_hangul(word) && !value::is_behind(word);
    let sex = words.iter().position(|word| WORDS.sex.contains(word))?;
    let is_behind = (1..=MOST_WORDS).contains(&sex) && words.iter().take(sex).all(is_word);
    is_behind.then_some(sex)
}

/// How many of `words` are the name they begin with. A Korean name ends with its word, unless that is a
/// family name that stands by itself.
fn front_words(words: &[&str]) -> usize {
    let Some(first) = words.first() else {
        return 0;
    };
    let syllables = |word: &str| word.chars().count();
    if !is_family(first) {
        // `Smith Haneul`: all words in other letters.
        let is_other = |word: &&&str| !word.contains(|c: char| is_syllable(c) || c.is_numeric());
        return words.iter().take_while(is_other).count().max(1);
    }
    let (mut taken, mut length) = (1, syllables(first));
    while let Some(next) = words.get(taken) {
        let fits = is_hangul(next)
            && !value::is_behind(next)
            && (syllables(next) == 1 && length < 4 || taken == 1 && syllables(next) <= 3);
        if !fits {
            break;
        }
        length += syllables(next);
        taken += 1;
        if syllables(next) > 1 {
            break;
        }
    }
    taken
}

/// The name that `text` begins with, and what is around it.
fn front_name(text: &str, form: Form) -> (String, String) {
    let words: Vec<&str> = text.split_whitespace().collect();
    let before = usize::from(form.is_sex_first && behind_sex(&words).is_some());
    let (before, words) = words.split_at(before);
    let mut taken = front_words(words);
    // `하늘 존 스미스 남`: the words up to the sex are the name.
    if let Some(sex) = sex_behind(words) {
        taken = taken.max(sex.saturating_sub(form.between));
    }
    // `김하늘(가나시 다라로 12)`: what is in brackets stays together, or half of it would look like a note. The
    // end may be in another cell, behind a comma.
    let is_open = |word: &&str| word.contains('(') && !word.contains(')');
    if words.iter().take(taken).any(is_open) {
        let end = words.iter().skip(taken).position(|word| word.contains(')'));
        taken = end.map_or(words.len(), |end| taken + end + 1);
    }
    let (name, behind) = words.split_at(taken.min(words.len()));
    (name.join(" "), [before, behind].concat().join(" "))
}

/// Puts the numbers and names that stand in one cell into columns of their own, wherever most cells of a
/// column hold both.
pub(super) fn take_apart(rows: Vec<Vec<String>>) -> Vec<Vec<String>> {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let plans: Vec<Option<Plan>> = (0..width).map(|column| Plan::of(&rows, column)).collect();
    if plans.iter().all(Option::is_none) {
        return rows;
    }
    let rows = rows.into_iter();
    rows.map(|row| {
        let cells = row.into_iter().zip(&plans);
        cells
            .flat_map(|(cell, plan)| match plan {
                Some(plan) => plan.apart(&cell),
                None => vec![cell],
            })
            .collect()
    })
    .collect()
}

/// How a column is taken apart: into numbers, the name, and the rest.
struct Plan {
    numbers: usize,
    has_rest: bool,
    form: Form,
}

impl Plan {
    fn of(rows: &[Vec<String>], column: usize) -> Option<Plan> {
        let cells = rows.iter().filter_map(|row| row.get(column));
        let cells: Vec<&String> = cells.filter(|cell| !cell.is_empty()).collect();
        let fronts = cells.iter().filter_map(|cell| front_numbers(cell));
        let fronts: Vec<(Vec<String>, &str)> = fronts.collect();
        let form = Form::of(fronts.iter().map(|(_, behind)| *behind));
        let entries = fronts.into_iter();
        let entries = entries.map(|(numbers, behind)| Entry::new(numbers, behind, form));
        let entries: Vec<Entry> = entries.filter(|entry| !entry.name.is_empty()).collect();
        let sure = entries
            .iter()
            .filter(|entry| value::is_surely_name(&entry.name));
        let names: HashSet<&str> = sure.clone().map(|entry| &*entry.name).collect();
        let is_most = entries.len() * 2 >= cells.len() && sure.count() * 5 >= entries.len() * 3;
        if entries.is_empty() || !is_most || names.len() * 2 < entries.len() {
            return None;
        }
        // `1. 생활 지도` in a column of notes only looks like one.
        let head = cells.iter().find_map(|cell| told::head(cell));
        if head.is_some_and(|(role, _)| role == Role::Note) {
            return None;
        }
        let mut counts = [0_usize; NUMBERS + 1];
        for entry in &entries {
            counts[entry.numbers.len()] += 1;
        }
        let numbers = (1..=NUMBERS).rev().max_by_key(|count| counts[*count])?;
        let with_rest = entries
            .iter()
            .filter(|entry| !entry.rest.is_empty())
            .count();
        // `번호 이름 비고` in one line of heads says that there is more.
        let is_wider =
            |cell: &&&String| head_words(cell).is_some_and(|words| words.len() > numbers + 1);
        let has_rest = with_rest * 2 >= entries.len() || cells.iter().any(|cell| is_wider(&cell));
        Some(Plan {
            numbers,
            has_rest,
            form,
        })
    }

    fn apart(&self, cell: &str) -> Vec<String> {
        let mut cells = vec![String::new(); self.numbers];
        let found = entry_in(cell, self.form);
        let (name, rest) = if let Some(words) = head_words(cell) {
            let mut words = words.into_iter();
            for cell in &mut cells {
                words.next().unwrap_or_default().clone_into(cell);
            }
            let mut words: Vec<&str> = words.collect();
            // The names are in one column, whatever stands before them in the lines.
            let name = words.iter().position(|word| told::is_name_head(word));
            let name = name.map_or("", |at| words.remove(at));
            (name.to_owned(), words.join(" "))
        } else if let Some(entry) = found.filter(|entry| entry.numbers.len() <= self.numbers) {
            // The number of the pupil is the one beside the name.
            for (cell, number) in cells.iter_mut().rev().zip(entry.numbers.into_iter().rev()) {
                *cell = number;
            }
            (entry.name, entry.rest)
        } else {
            // A title, a sum or a remark, which stays as it is.
            if let Some(first) = cells.first_mut() {
                cell.clone_into(first);
            }
            (String::new(), String::new())
        };
        if self.has_rest {
            cells.extend([name, rest]);
        } else {
            cells.push(tidy(&format!("{name} {rest}")));
        }
        cells
    }
}

/// The words of a cell that holds the heads of several columns, that of the names among them: `번호 이름`.
/// Without that one they are a title: `학부모 연락처`.
fn head_words(cell: &str) -> Option<Vec<&str>> {
    // `30202 이바다 이름 변경` has such a word in its note.
    if cell.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let words: Vec<&str> = cell.split_whitespace().collect();
    let heads: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
    let has_name = words.iter().any(|word| told::is_name_head(word));
    (words.len() > 1 && has_name && told::is_head(&heads)).then_some(words)
}
