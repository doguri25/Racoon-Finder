//! What stands beside a number: the word before it, the cell to its left, the head of its column.
//!
//! A number has no meaning by itself. Thirteen digits are the number of a person or of a box of biscuits,
//! and only the words near them tell which. [`Near`] finds these words once for a text, and then answers
//! for any place in it.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::LazyLock;

use crate::fold::{Folded, Gap, Letter, Lexicon, Part, STEP};
use crate::key::is_letter;
use crate::names::is_word_end;
use crate::paste::Role;
use crate::words::{WORDS, words};

const LABELS: &str = include_str!("words/labels.txt");
const OFFICE: &str = include_str!("words/office.txt");
const BANKS: &str = include_str!("words/banks.txt");

/// How many letters before a number its word may end, in another line and in the same one.
pub(crate) const BEFORE: usize = 30;
const BEFORE_IN_LINE: usize = 80;
/// How many letters may stand between two words that both say what comes: `계좌번호, 예금주`.
const BETWEEN: usize = 4;
/// How many letters behind a number its word may begin: `000-00-0000-000(계좌)`.
const BEHIND: usize = 2;
/// The same for what says that it is one of an office: `(031)000-1234 / 팩스 …`.
const OFFICE_BEHIND: usize = 15;
/// How many letters before the end of a line a word still says what the next line is: `주소:`.
const AT_END: usize = 1;
/// The most words that are looked at for one number.
const MOST_WORDS: usize = 24;
/// The longest head of a column.
const LONGEST_HEAD: usize = 40;
/// A head has fewer digits in a row than this: `연락처 1`, `2027년`.
const HEAD_DIGITS: usize = 5;
/// The most digits of a day. What has more of them is a number of its own.
const DAY: usize = 8;
/// The fewest digits that stand with blanks between them and are still one number. A form has a box for
/// each digit of a number.
const SPREAD: usize = 10;

/// What a word says of the number beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Label {
    Resident,
    /// A number of the same form that is nobody's.
    Company,
    Passport,
    Licence,
    Card,
    Account,
    Phone,
    Birth,
    Born,
    /// The day may be one of a party.
    Birthday,
    Address,
    /// Something else that has a number.
    Other,
    // Those above say what a number is, and those below more about it.
    Number,
    Pay,
    Bank,
    Home,
    Name,
    With,
    Nothing,
    Office,
    Place,
}

/// The files, their sections, and what the words in them are.
const SECTIONS: [(&str, &str, Label); 20] = [
    (LABELS, "resident", Label::Resident),
    (LABELS, "company", Label::Company),
    (LABELS, "passport", Label::Passport),
    (LABELS, "licence", Label::Licence),
    (LABELS, "card", Label::Card),
    (LABELS, "account", Label::Account),
    (LABELS, "pay", Label::Pay),
    (LABELS, "phone", Label::Phone),
    (LABELS, "home", Label::Home),
    (LABELS, "birth", Label::Birth),
    (LABELS, "born", Label::Born),
    (LABELS, "birthday", Label::Birthday),
    (LABELS, "address", Label::Address),
    (LABELS, "other", Label::Other),
    (LABELS, "name", Label::Name),
    (LABELS, "with", Label::With),
    (LABELS, "nothing", Label::Nothing),
    (OFFICE, "office", Label::Office),
    (OFFICE, "place", Label::Place),
    (BANKS, "", Label::Bank),
];

/// The words of the files as they are looked for.
static WRITTEN: LazyLock<Lexicon<Label>> = LazyLock::new(|| {
    let all = SECTIONS.iter().flat_map(|(file, section, label)| {
        words(file, section).map(|word| (word.chars().collect(), *label))
    });
    Lexicon::new(all)
});

impl Label {
    fn is_kind(self) -> bool {
        (self as u8) < Label::Number as u8
    }
}

/// What the words near a number say, all together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Labels(u32);

impl Labels {
    fn add(&mut self, label: Label) {
        self.0 |= 1 << label as u8;
    }

    pub(crate) fn has(self, label: Label) -> bool {
        self.0 & (1 << label as u8) != 0
    }

    pub(crate) fn is_empty(self) -> bool {
        self.0 == 0
    }

    fn has_kind(self) -> bool {
        self.0 & ((1 << Label::Number as u8) - 1) != 0
    }

    /// Whether they stand over a column and not in it. What is left are words that are answers as well:
    /// the name of a bank, `자택`, `본인`.
    fn is_over(self) -> bool {
        self.has_kind() || self.has(Label::Name) || self.has(Label::Number)
    }

    /// The same, and they say what is below them even when they stand alone in their row.
    fn is_over_alone(self) -> bool {
        Labels(self.0 & !(1 << Label::Other as u8)).is_over()
    }

    /// What they say of a number below, when they are an answer themselves.
    fn of_answer(self) -> Labels {
        let more = [Label::Pay, Label::Bank, Label::Home];
        let more = more
            .into_iter()
            .fold(0, |all, label| all | 1 << label as u8);
        let kinds = (1 << Label::Other as u8) - 1;
        Labels(self.0 & (kinds | more))
    }
}

/// A word that says something, and the letters it takes.
#[derive(Clone, Copy)]
struct Said {
    from: usize,
    to: usize,
    label: Label,
}

/// Digits that stand together.
#[derive(Clone, Copy)]
pub(crate) struct Run {
    pub(crate) from: usize,
    pub(crate) to: usize,
    /// There were blanks between them: `9 9 1 2 3 1`.
    pub(crate) is_spread: bool,
}

impl Run {
    pub(crate) fn len(self) -> usize {
        self.to - self.from
    }
}

/// What stands over a column from some line on.
struct Head {
    column: usize,
    line: usize,
    table: usize,
    labels: Labels,
    /// Whether the whole row is made of such words.
    is_row: bool,
}

/// A row with words that may stand over columns.
struct Above {
    line: usize,
    table: usize,
    /// No cell of it is empty or a number.
    may_be_row: bool,
    cells: Vec<Word>,
}

/// A cell of such a row.
struct Word {
    column: usize,
    /// What it says when it is nothing but such words.
    labels: Option<Labels>,
    /// It is what somebody wrote below a head.
    is_answer: bool,
    /// The words that are anywhere in it.
    within: Labels,
}

/// A text with all that is known of its places.
pub(crate) struct Near {
    pub(crate) folded: Folded,
    pub(crate) runs: Vec<Run>,
    said: Vec<Said>,
    /// In the order of their columns, and in each from above.
    heads: Vec<Head>,
    /// For each column of a table the first line that has letters in it.
    lettered: HashMap<(usize, usize), usize>,
}

impl Near {
    /// Looks through `text`. `others` are texts of the same grid, whose cells have the same places.
    pub(crate) fn of(
        text: &str,
        others: Option<&[&str]>,
        cancel: &dyn Fn() -> bool,
    ) -> Option<Near> {
        let (mut near, mut above) = Near::alone(text, others.is_some(), cancel)?;
        let lines =
            |near: &Near| -> Vec<usize> { near.folded.rows.iter().map(|row| row.line).collect() };
        let mut written = lines(&near);
        let is_it = |other: &str| std::ptr::eq(other, text) || other == text;
        for other in others
            .unwrap_or_default()
            .iter()
            .filter(|other| !is_it(other))
        {
            let (other, rows) = Near::alone(other, true, cancel)?;
            above.extend(rows);
            written.extend(lines(&other));
            for (column, line) in other.lettered {
                let first = near.lettered.entry(column).or_insert(line);
                *first = line.min(*first);
            }
        }
        written.sort_unstable();
        near.heads = heads(above, others.map(|_| &*written));
        Some(near)
    }

    /// Looks through one text. What stands over its columns is known when the other pieces are read too.
    fn alone(text: &str, is_grid: bool, cancel: &dyn Fn() -> bool) -> Option<(Near, Vec<Above>)> {
        let folded = Folded::of(text, is_grid, cancel)?;
        let said = said(&folded, cancel)?;
        let mut near = Near {
            runs: runs(&folded.letters),
            folded,
            said,
            heads: Vec::new(),
            lettered: HashMap::new(),
        };
        let above = near.find_above();
        (!cancel()).then_some((near, above))
    }

    pub(crate) fn letters(&self) -> &[Letter] {
        &self.folded.letters
    }

    /// The part that the letter `at` is in.
    pub(crate) fn part(&self, at: usize) -> Option<Part> {
        self.folded.parts.get(self.folded.part_at(at)).copied()
    }

    /// The part before `part` in the same row.
    pub(crate) fn left(&self, part: Part) -> Option<Part> {
        let row = self.folded.rows.get(part.row?)?;
        let at = self.folded.part_at(part.from).checked_sub(1)?;
        row.parts.contains(&at).then(|| self.folded.parts[at])
    }

    /// The digits that end before the letter `at`, by their place among the runs.
    pub(crate) fn run_before(&self, at: usize) -> Option<usize> {
        let run = self.runs.partition_point(|run| run.to < at);
        self.runs.get(run).filter(|run| run.to == at).map(|_| run)
    }

    /// The digits that begin at the letter `at`.
    pub(crate) fn run_at(&self, at: usize) -> Option<usize> {
        let run = self.runs.partition_point(|run| run.from < at);
        self.runs.get(run).filter(|run| run.from == at).map(|_| run)
    }

    /// The letters of the line that the letter `at` is in, with all its cells.
    pub(crate) fn line(&self, at: usize) -> Range<usize> {
        let Some(part) = self.part(at) else {
            return at..at;
        };
        let row = part.row.and_then(|row| self.folded.rows.get(row));
        let parts = row.map(|row| &self.folded.parts[row.parts.clone()]);
        match parts {
            Some([first, .., last]) => first.from..last.to,
            _ => part.from..part.to,
        }
    }

    /// Which table the row of `part` is of, and its column there.
    pub(crate) fn column(&self, part: Part) -> Option<(usize, usize)> {
        let row = self.folded.rows.get(part.row?)?;
        Some((row.table, part.column))
    }

    /// What the words near the letters `from..to` say they are.
    pub(crate) fn labels(&self, from: usize, to: usize) -> Labels {
        self.labels_within(from, to, BEFORE)
    }

    /// The same, when in a text that is no table the word is no farther than `most` letters before.
    pub(crate) fn labels_within(&self, from: usize, to: usize, most: usize) -> Labels {
        let Some(part) = self.part(from) else {
            return Labels::default();
        };
        let mut own = self.before(from, part, most);
        if own.is_empty() {
            own = self.behind(to, part);
        }
        if !own.is_empty() || part.row.is_none() {
            return own;
        }
        let left = self.left(part).and_then(|left| self.said_by(left));
        let left = left.unwrap_or_default();
        if left.has_kind() {
            return left;
        }
        // The name of a bank beside it says less than the head of the column.
        let head = self.head(part).unwrap_or_default();
        Labels(left.0 | head.0)
    }

    /// The nearest words before `from` that say what it is: one, or several side by side.
    fn before(&self, from: usize, part: Part, most: usize) -> Labels {
        let mut labels = Labels::default();
        let behind = self.said.partition_point(|said| said.to <= from);
        // Where the word nearest to it begins.
        let mut next = None;
        for said in self.said[..behind].iter().rev().take(MOST_WORDS) {
            let is_in_line = said.from >= part.from;
            let most = if is_in_line && most == BEFORE {
                BEFORE_IN_LINE
            } else {
                most
            };
            let is_near = from - said.to <= most && (is_in_line || part.row.is_none());
            let is_beside = next.is_none_or(|next: usize| next - said.to <= BETWEEN);
            if !is_near || !is_beside {
                break;
            }
            if said.label.is_kind() || next.is_some() {
                labels.add(said.label);
                next = Some(said.from);
            }
        }
        labels
    }

    fn behind(&self, to: usize, part: Part) -> Labels {
        let mut labels = Labels::default();
        let first = self.said.partition_point(|said| said.from < to);
        if let Some(said) = self.said.get(first)
            && said.to <= part.to
            && said.from - to <= BEHIND
            && said.label.is_kind()
        {
            labels.add(said.label);
        }
        labels
    }

    /// Whether a word for `label` ends within `most` letters before `from`, in the same cell or line.
    pub(crate) fn has_before(&self, from: usize, label: Label, most: usize) -> bool {
        let begin = self.part(from).map_or(from, |part| part.from);
        let behind = self.said.partition_point(|said| said.to <= from);
        let said = self.said[..behind].iter().rev().take(MOST_WORDS);
        said.take_while(|said| said.from >= begin && from - said.to <= most)
            .any(|said| said.label == label)
    }

    /// Whether the word for `label` near the number `from..to` is the one of another number, which stands
    /// between them or behind the word: `사업자등록번호 000-00-00000, 대표자 …`.
    pub(crate) fn is_of_another(&self, from: usize, to: usize, label: Label) -> bool {
        let Some(part) = self.part(from) else {
            return false;
        };
        let behind = self.said.partition_point(|said| said.to <= from);
        let mut before = self.said[..behind].iter().rev().take(MOST_WORDS);
        let word = before.find(|said| said.label == label);
        let word = word.filter(|said| {
            let far = from - said.to;
            far <= BEFORE_IN_LINE && said.from >= part.from || far <= BEFORE && part.row.is_none()
        });
        if let Some(word) = word {
            return digits(&self.letters()[word.to..from]) > DAY;
        }
        let first = self.said.partition_point(|said| said.from < to);
        let word = self.said.get(first).filter(|said| said.label == label);
        word.is_some_and(|word| {
            let next = self.runs.partition_point(|run| run.from < word.to);
            let next = self.runs.get(next);
            next.is_some_and(|next| next.from - word.to <= BEHIND)
        })
    }

    /// Whether a word for `label` begins within `most` letters behind `to`, in the same cell or line.
    pub(crate) fn has_behind(&self, to: usize, label: Label, most: usize) -> bool {
        let last = to.checked_sub(1).and_then(|last| self.part(last));
        let end = last.map_or(to, |part| part.to);
        let first = self.said.partition_point(|said| said.from < to);
        let said = self.said[first..].iter().take(MOST_WORDS);
        said.take_while(|said| said.to <= end && said.from - to <= most)
            .any(|said| said.label == label)
    }

    /// Where the nearest word for `label` before `from` ends, in the same cell or line, or at the end of the
    /// line before: a form that was read has a line for each of its cells.
    pub(crate) fn end_of_word(&self, from: usize, label: Label, most: usize) -> Option<usize> {
        let part = self.part(from)?;
        let begin = match part.row {
            Some(_) => part.from,
            None => part.from.saturating_sub(AT_END),
        };
        let behind = self.said.partition_point(|said| said.to <= from);
        let said = self.said[..behind].iter().rev().take(MOST_WORDS);
        let mut said = said.take_while(|said| said.to >= begin && from - said.to <= most);
        said.find(|said| said.label == label).map(|said| said.to)
    }

    /// Whether the cell to the left of `part` is a word for an address and nothing else.
    pub(crate) fn is_beside_address(&self, part: Part) -> bool {
        let left = self.left(part).and_then(|left| self.said_by(left));
        left.is_some_and(|labels| labels.has(Label::Address)) && self.whole(part).is_none()
    }

    /// Whether a word right before `at` ends there, with nothing between. `tel010-…` is one.
    pub(crate) fn is_behind_word(&self, at: usize) -> bool {
        let behind = self.said.partition_point(|said| said.to < at);
        self.said.get(behind).is_some_and(|said| said.to == at)
    }

    /// What stands over the column of `part`. `None`: nothing that is known.
    pub(crate) fn head(&self, part: Part) -> Option<Labels> {
        self.head_of(part).map(|head| head.labels)
    }

    /// Whether `part` is below the word for an address, in a table that has a row of such words.
    pub(crate) fn is_below_address(&self, part: Part) -> bool {
        self.head_of(part)
            .is_some_and(|head| head.is_row && head.labels.has(Label::Address))
            && self.whole(part).is_none()
    }

    fn head_of(&self, part: Part) -> Option<&Head> {
        let row = self.folded.rows.get(part.row?)?;
        let at = (part.column, row.line);
        let behind = self
            .heads
            .partition_point(|head| (head.column, head.line) < at);
        let head = self.heads.get(behind.checked_sub(1)?)?;
        (head.column == part.column && head.table == row.table).then_some(head)
    }

    /// Whether the column of `part` has letters in it above its row: a word that nobody knows here.
    pub(crate) fn is_lettered_above(&self, part: Part) -> bool {
        let Some(row) = part.row.and_then(|row| self.folded.rows.get(row)) else {
            return false;
        };
        let first = self.lettered.get(&(row.table, part.column));
        first.is_some_and(|line| *line < row.line)
    }

    /// Whether the words near `from..to` say that it is one of an office. `is_pupil` tells whether a pupil
    /// is named between two places.
    pub(crate) fn is_office(
        &self,
        (from, to): (usize, usize),
        label: Label,
        is_pupil: &dyn Fn(usize, usize) -> bool,
    ) -> bool {
        let Some(part) = self.part(from) else {
            return false;
        };
        // In a row all cells before it count, as the office may stand first and its phone last.
        let line = self.line(from);
        let behind = self.said.partition_point(|said| said.to <= from);
        for said in self.said[..behind].iter().rev().take(MOST_WORDS) {
            let is_in_line = said.from >= line.start;
            let far = from - said.to;
            if far > BEFORE_IN_LINE || !(is_in_line || (part.row.is_none() && far <= BEFORE)) {
                break;
            }
            if said.label == Label::Home {
                return false;
            }
            if said.label == label {
                return !is_pupil(said.to, from);
            }
        }
        let first = self.said.partition_point(|said| said.from < to);
        let mut later = self.said[first..].iter().take(MOST_WORDS);
        let is_behind = later
            .find(|said| said.label == label)
            .is_some_and(|said| said.to <= line.end && said.from - to <= OFFICE_BEHIND);
        let is_headed = self.head(part).is_some_and(|head| head.has(label));
        (is_behind || is_headed || self.is_row_of(part, label)) && !is_pupil(line.start, from)
    }

    /// Whether the head of a cell before `part` in its row is a word for `label`, and none of them one for a
    /// name: a list of schools with their phones, and not one of persons with their schools.
    fn is_row_of(&self, part: Part, label: Label) -> bool {
        let Some(row) = part.row.and_then(|row| self.folded.rows.get(row)) else {
            return false;
        };
        let own = self.folded.part_at(part.from);
        let before = &self.folded.parts[row.parts.start..own];
        let heads = before.iter().rev().take(MOST_WORDS);
        let mut is_one = false;
        for head in heads.filter_map(|part| self.head(*part)) {
            if head.has(Label::Name) {
                return false;
            }
            is_one |= head.has(label);
        }
        is_one
    }

    /// What the cell `part` says when it is nothing but a word for what stands below it. With a number in
    /// it, or a day, it is an answer: `농협 3020000000011`, `2018. 3. 5.(음력)`.
    fn whole(&self, part: Part) -> Option<Labels> {
        let letters = self.letters().get(part.from..part.to)?;
        self.said_by(part)
            .filter(|labels| !is_answer(letters, *labels))
    }

    /// The same for a cell that may be an answer, and for one that stands beside another.
    fn said_by(&self, part: Part) -> Option<Labels> {
        let letters = self.letters().get(part.from..part.to)?;
        if letters.len() > LONGEST_HEAD {
            return None;
        }
        let mut labels = Labels::default();
        let mut is_lettered = false;
        let first = self.said.partition_point(|said| said.from < part.from);
        let mut said = self.said[first..]
            .iter()
            .take_while(|said| said.to <= part.to)
            .peekable();
        for (at, letter) in letters.iter().enumerate() {
            let at = part.from + at;
            while said.next_if(|said| said.to <= at).is_some() {}
            if !is_letter(letter.c) {
                continue;
            }
            is_lettered = true;
            match said.peek().filter(|said| said.from <= at) {
                Some(said) if said.label != Label::Nothing => labels.add(said.label),
                // `연락처(모)`: one of the parents.
                None if self.is_parent(at, part) => labels.add(Label::Home),
                _ => return None,
            }
        }
        is_lettered.then_some(labels)
    }

    /// Whether the letter `at` stands alone in its cell and means a parent.
    fn is_parent(&self, at: usize, part: Part) -> bool {
        let letters = self.letters();
        let has_letter = |at: usize| {
            let is_within = (part.from..part.to).contains(&at);
            is_within && is_letter(letters[at].c)
        };
        let is_alone = !at.checked_sub(1).is_some_and(has_letter) && !has_letter(at + 1);
        is_alone && WORDS.private_all.contains(&*letters[at].c.to_string())
    }

    /// The words for a number that are anywhere in the cell `part`.
    fn within(&self, part: Part) -> Labels {
        let mut labels = Labels::default();
        let first = self.said.partition_point(|said| said.from < part.from);
        let said = self.said[first..]
            .iter()
            .take_while(|said| said.to <= part.to);
        for said in said.take(MOST_WORDS) {
            labels.add(said.label);
        }
        labels
    }

    /// Finds the rows that have words for what is below them, and where each column has its first letters.
    fn find_above(&mut self) -> Vec<Above> {
        let mut above = Vec::new();
        for row in &self.folded.rows {
            let parts = &self.folded.parts[row.parts.clone()];
            let mut may_be_row = true;
            let mut is_known = false;
            let mut cells = Vec::new();
            for part in parts {
                let letters = &self.folded.letters[part.from..part.to];
                let has_letters = letters.iter().any(|letter| is_letter(letter.c));
                let said = self.said_by(*part);
                let is_answer = said.is_some_and(|labels| is_answer(letters, labels));
                if has_letters && !is_answer {
                    let first = self.lettered.entry((row.table, part.column));
                    first.or_insert(row.line);
                }
                if letters.len() > LONGEST_HEAD || !has_letters {
                    may_be_row = false;
                    continue;
                }
                let labels = match (said, listed(letters)) {
                    (Some(one), Some(other)) => Some(Labels(one.0 | other.0)),
                    (one, other) => one.or(other),
                };
                is_known |= labels.is_some();
                may_be_row &= if is_answer {
                    !is_number(letters)
                } else {
                    labels.is_some() || !has_long_number(letters)
                };
                cells.push((*part, labels, is_answer));
            }
            if !is_known {
                continue;
            }
            let cells = cells.into_iter().map(|(part, labels, is_answer)| Word {
                column: part.column,
                labels,
                is_answer,
                within: self.within(part),
            });
            above.push(Above {
                line: row.line,
                table: row.table,
                may_be_row,
                cells: cells.collect(),
            });
        }
        above
    }
}

/// What stands over the columns, in the order of these and in each from above. `rows` are those of all
/// pieces of a sheet: one of them has the heads, and the others nothing but answers. `written` are the
/// lines of a grid that have something in them; behind an empty one a second list may begin.
fn heads(mut rows: Vec<Above>, written: Option<&[usize]>) -> Vec<Head> {
    let is_apart = |line: usize| {
        let before = line.checked_sub(1);
        before.is_some_and(|before| {
            written.is_some_and(|written| written.binary_search(&before).is_err())
        })
    };
    rows.sort_by_key(|row| (row.table, row.line));
    let mut heads = Vec::new();
    // The tables that had a row of them last, and an answer.
    let (mut headed, mut answered) = (None, None);
    // The columns whose head says what is in them, and what is known of the others.
    let mut told = HashSet::new();
    let mut others: HashMap<_, Labels> = HashMap::new();
    for row in rows {
        let is_lower = headed == Some(row.table);
        let is_below = is_lower || answered == Some(row.table);
        let words = row.cells.iter().filter(|cell| !cell.is_answer);
        let known = words.filter_map(|cell| cell.labels);
        let is_row = row.may_be_row
            && if is_lower {
                let fewest = if is_apart(row.line) { 1 } else { 2 };
                known.clone().count() >= fewest && known.clone().any(Labels::is_over)
            } else {
                // Below an answer `본인` is one too.
                known.clone().any(|labels| !is_below || labels.is_over())
            };
        if is_row {
            headed = Some(row.table);
        }
        for cell in row.cells {
            let column = (row.table, cell.column);
            let is_head =
                |labels: Labels| !cell.is_answer && (is_row || !is_below || labels.is_over_alone());
            let labels = match cell.labels {
                Some(labels) if is_head(labels) => labels,
                // `생년월일(여섯 자리)` is a head among others, and nothing by itself.
                None if is_row => cell.within,
                // `농협` before one number says it of those below too, when nothing else does.
                Some(labels) if !told.contains(&column) => {
                    answered = Some(row.table);
                    let known = others.entry(column).or_default();
                    *known = Labels(known.0 | labels.of_answer().0);
                    if !known.is_empty() {
                        heads.push(Head {
                            column: cell.column,
                            line: row.line,
                            table: row.table,
                            labels: *known,
                            is_row: false,
                        });
                    }
                    continue;
                }
                _ => continue,
            };
            if labels.is_over_alone() {
                told.insert(column);
                others.remove(&column);
            } else {
                told.remove(&column);
                others.insert(column, labels);
            }
            heads.push(Head {
                column: cell.column,
                line: row.line,
                table: row.table,
                labels,
                is_row,
            });
        }
    }
    heads.sort_by_key(|head| (head.column, head.line));
    heads
}

/// Whether the digits that end before `to` are a sum of money.
pub(crate) fn is_price(near: &Near, to: usize) -> bool {
    let behind = near.letters().get(to);
    let behind = behind.filter(|letter| letter.gap <= Gap::Space);
    behind.is_some_and(|letter| words(LABELS, "money").any(|word| word.chars().eq([letter.c])))
}

/// Whether the word that stands before the number of a post district ends before `to`.
pub(crate) fn is_post(near: &Near, to: usize) -> bool {
    let letters = near.letters();
    let is_open = to > 0 && matches!(letters[to - 1].c, '(' | ')' | ':');
    let end = to - usize::from(is_open);
    let mut post = words(OFFICE, "post");
    post.any(|word| {
        let from = near.folded.ends_with(end, word, Gap::Space);
        from.is_some_and(|from| {
            let before = near.folded.joined_before(from);
            !before.is_some_and(crate::key::is_syllable)
        })
    })
}

/// What a cell of a class list says when the reading of pasted lists knows it: `번호`, `반`.
fn listed(letters: &[Letter]) -> Option<Labels> {
    let word = letters.iter().map(|letter| letter.c);
    let word: String = word.filter(|c| c.is_alphanumeric()).collect();
    let (role, _) = WORDS.heads.get(&*word)?;
    let mut labels = Labels::default();
    labels.add(match role {
        Role::Number | Role::SchoolNumber => Label::Number,
        Role::Name => Label::Name,
        _ => Label::Other,
    });
    Some(labels)
}

/// Whether a cell of such words is what somebody wrote below or beside one: it has a number in it, or a day
/// and no word for what that is. `연락처(2027. 3. 5. 현재)` is none.
fn is_answer(letters: &[Letter], labels: Labels) -> bool {
    is_number(letters) || (digits(letters) >= HEAD_DIGITS && !labels.has_kind())
}

fn digits(letters: &[Letter]) -> usize {
    let digits = letters.iter().filter(|letter| letter.c.is_ascii_digit());
    digits.count()
}

/// Whether a number is among the `letters`, and not only a day.
fn is_number(letters: &[Letter]) -> bool {
    has_long_number(letters) || digits(letters) > DAY
}

fn has_long_number(letters: &[Letter]) -> bool {
    let mut digits = letters.split(|letter| !letter.c.is_ascii_digit());
    digits.any(|digits| digits.len() >= HEAD_DIGITS)
}

/// Finds all the words of the files in a text.
fn said(folded: &Folded, cancel: &dyn Fn() -> bool) -> Option<Vec<Said>> {
    let letters = &folded.letters;
    let mut all = Vec::new();
    let mut found = Vec::new();
    let mut at = 0;
    let mut asked = 0;
    while at < letters.len() {
        if at >= asked {
            if cancel() {
                return None;
            }
            asked = at + STEP;
        }
        WRITTEN.at(letters, at, Gap::Space, &mut found);
        let word = found.iter().rev().find(|(word, label)| {
            let to = at + word.len();
            let is_latin = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphabetic());
            let is_cut = (word[0].is_ascii_alphabetic() && is_latin(folded.joined_before(at)))
                || (word[word.len() - 1].is_ascii_alphabetic()
                    && is_latin(folded.joined_behind(to)));
            // `생일은`, and not `생일잔치` or `출생지`.
            let must_end = matches!(label, Label::Born | Label::Birthday);
            !is_cut && (!must_end || is_word_end(folded, to))
        });
        let Some((word, label)) = word else {
            at += 1;
            continue;
        };
        let to = at + word.len();
        all.push(Said {
            from: at,
            to,
            label: *label,
        });
        at = to;
    }
    Some(all)
}

/// Finds the digits of a text.
fn runs(letters: &[Letter]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for (at, letter) in letters.iter().enumerate() {
        if !letter.c.is_ascii_digit() {
            continue;
        }
        match runs.last_mut() {
            Some(run) if run.to == at && letter.gap <= Gap::Unseen => run.to += 1,
            _ => runs.push(Run {
                from: at,
                to: at + 1,
                is_spread: false,
            }),
        }
    }
    gather(&runs, letters)
}

/// Puts digits together that stand alone, when there are enough of them for a number.
fn gather(runs: &[Run], letters: &[Letter]) -> Vec<Run> {
    // Whether `next` is the next digit of the same number: a blank is between them, or a dash.
    let is_next = |run: &Run, next: &Run| {
        let between = &letters[run.to..next.from];
        let is_dash = matches!(between, [sign] if sign.c == '-' && sign.gap <= Gap::Space);
        next.len() == 1 && letters[next.from].gap <= Gap::Space && (between.is_empty() || is_dash)
    };
    let mut gathered: Vec<Run> = Vec::with_capacity(runs.len());
    let mut at = 0;
    while let Some(run) = runs.get(at) {
        let mut end = at + 1;
        if run.len() == 1 {
            while runs
                .get(end)
                .is_some_and(|next| is_next(&runs[end - 1], next))
            {
                end += 1;
            }
        }
        if end - at < SPREAD {
            gathered.extend(&runs[at..end]);
        } else {
            let mut whole = Run {
                is_spread: true,
                ..*run
            };
            for next in &runs[at + 1..end] {
                if next.from == whole.to {
                    whole.to = next.to;
                } else {
                    gathered.push(whole);
                    whole = Run {
                        is_spread: true,
                        ..*next
                    };
                }
            }
            gathered.push(whole);
        }
        at = end;
    }
    gathered
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::key;

    #[test]
    fn every_section_is_read_and_every_word_is_written_as_it_is_compared() {
        for file in [LABELS, OFFICE, BANKS] {
            let mut told = HashSet::new();
            let sections = SECTIONS.iter().filter(|(of, _, _)| *of == file);
            for (_, section, _) in sections {
                let all: Vec<_> = words(file, section).collect();
                assert!(!all.is_empty(), "[{section}] is empty");
                for word in all {
                    assert_eq!(key(word), word, "[{section}]");
                    assert!(told.insert(word), "{word} is there twice");
                }
            }
            let lines = file.lines().map(str::trim);
            let lines = lines.filter(|line| !line.is_empty() && !line.starts_with(['#', '[']));
            let others = match file {
                OFFICE => words(OFFICE, "post").chain(words(OFFICE, "mail")).count(),
                LABELS => words(LABELS, "money").count(),
                _ => 0,
            };
            assert_eq!(lines.count(), told.len() + others, "a section nobody reads");
        }
    }
}
