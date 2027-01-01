//! A table whose cells came in a line each, as a word processor gives them: which cells are a row.
//!
//! A cell that is missing moves all that follow by one, and would give each number to the next name. So
//! the cells are only put together when the numbers and the names come back at the same places all the
//! way down; otherwise it is said that they cannot be.

use super::{Role, told, value};

/// The most cells of a row without words over them.
const WIDEST: usize = 8;
/// The most with them, as they tell how many there are.
const WIDEST_WITH_HEADS: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Blank,
    Number,
    Name,
    /// A name from abroad, or words.
    Words,
    Nobody,
    Head(Role),
    Total,
    Other,
}

impl Kind {
    fn of(line: &str) -> Kind {
        if line.is_empty() {
            Kind::Blank
        } else if value::number(line).is_some() || value::school(line, false).is_some() {
            Kind::Number
        } else if let Some((role, _)) = told::head(line).filter(|_| !is_of_somebody(line)) {
            Kind::Head(role)
        } else if value::is_nobody(line) {
            Kind::Nobody
        } else if is_total(line) {
            Kind::Total
        } else if value::is_surely_name(line) {
            Kind::Name
        } else if value::name(line).is_some() {
            Kind::Words
        } else {
            Kind::Other
        }
    }

    fn is_head(self) -> bool {
        matches!(self, Kind::Head(_))
    }
}

fn is_total(line: &str) -> bool {
    told::is_total(&[line.to_owned()])
}

/// Whether the line names somebody who is no pupil (`담임 정다운`) and is not over a column of them
/// (`담임 성명`).
fn is_of_somebody(line: &str) -> bool {
    let last = line.split_whitespace().skip(1).last();
    last.is_some_and(|last| told::head(last).is_none()) && is_total(line)
}

/// How the lines become rows.
pub(super) enum Rows {
    /// The cells of the rows.
    Found(Vec<Vec<String>>),
    /// Each line is a row of its own.
    Whole(Vec<String>),
    /// The lines are cells, and their rows cannot be told.
    Apart,
}

pub(super) fn rows(lines: Vec<String>) -> Rows {
    let kinds: Vec<Kind> = lines.iter().map(|line| Kind::of(line)).collect();
    let count = |kind: Kind| kinds.iter().filter(|other| **other == kind).count();
    let (numbers, names) = (count(Kind::Number), count(Kind::Name));
    let with_both = lines.iter().filter_map(|line| super::cells::entry(line));
    let with_both = with_both.filter(|entry| !entry.name.is_empty()).count();
    // A number among many names is that of a page, and one among lines with both is an empty place.
    if numbers * 4 < names || names == 0 || numbers <= with_both {
        return Rows::Whole(lines);
    }
    let all = Lines {
        kinds: &kinds,
        texts: &lines,
    };
    let Some(mut widths) = all.widths().or_else(|| all.widths_of_each()) else {
        return Rows::Apart;
    };
    // What is above and below a table are rows of one cell.
    widths.reverse();
    let mut lines = lines.into_iter().peekable();
    let mut rows = Vec::new();
    while lines.peek().is_some() {
        let width = widths.pop().unwrap_or(1).max(1);
        rows.push(lines.by_ref().take(width).collect());
    }
    Rows::Found(rows)
}

/// Lines, and what each of them is.
#[derive(Clone, Copy)]
struct Lines<'a> {
    kinds: &'a [Kind],
    texts: &'a [String],
}

impl<'a> Lines<'a> {
    fn part(self, from: usize, to: usize) -> Option<Lines<'a>> {
        Some(Lines {
            kinds: self.kinds.get(from..to)?,
            texts: self.texts.get(from..to)?,
        })
    }

    /// How many cells each row has when the lines are one table with what is above and below it.
    fn widths(self) -> Option<Vec<usize>> {
        let first = self.kinds.iter().position(|kind| *kind == Kind::Number)?;
        let above = self.kinds.get(..first)?;
        if above.contains(&Kind::Head(Role::Name)) {
            self.below_heads(above)
        } else {
            self.without_heads(first)
        }
    }

    /// The same of several tables, each with its heads: the classes of a grade.
    fn widths_of_each(self) -> Option<Vec<usize>> {
        let is_head = |at: usize| self.kinds.get(at).is_some_and(|kind| kind.is_head());
        let starts = (0..self.kinds.len()).filter(|at| {
            let is_first = is_head(*at) && !at.checked_sub(1).is_some_and(is_head);
            let run = self
                .kinds
                .iter()
                .skip(*at)
                .take_while(|kind| kind.is_head());
            is_first
                && run
                    .take(WIDEST_WITH_HEADS)
                    .any(|kind| *kind == Kind::Head(Role::Name))
        });
        let mut starts: Vec<usize> = starts.collect();
        if starts.len() < 2 {
            return None;
        }
        // What is above the first heads goes with them.
        starts.remove(0);
        let ends = starts.iter().copied().chain([self.kinds.len()]);
        let starts = std::iter::once(0).chain(starts.iter().copied());
        let mut widths = Vec::new();
        for (start, end) in starts.zip(ends) {
            let mut of_part = self.part(start, end)?.widths()?;
            let covered: usize = of_part.iter().sum();
            of_part.extend((start + covered..end).map(|_| 1));
            widths.extend(of_part);
        }
        Some(widths)
    }

    /// Rows that are as wide as the heads are many.
    fn below_heads(self, above: &[Kind]) -> Option<Vec<usize>> {
        let top = above.iter().position(|kind| kind.is_head())?;
        let last = above.iter().rposition(|kind| kind.is_head())?;
        // Behind the last known head there may be others that nobody knows.
        (last + 1..=above.len()).find_map(|start| {
            let width = start - top;
            let is_usual = (2..=WIDEST_WITH_HEADS).contains(&width);
            let cells = Cells {
                kinds: self.kinds.get(start..).filter(|_| is_usual)?,
                width,
                heads: self.kinds.get(top..start)?,
            };
            let mut widths = vec![1; top];
            widths.push(width);
            widths.extend(cells.widths(true)?);
            Some(widths)
        })
    }

    /// Rows of any width, the narrowest first. `first` is where the first number is.
    fn without_heads(self, first: usize) -> Option<Vec<usize>> {
        (2..=WIDEST).find_map(|width| {
            let starts = (first + 1).saturating_sub(width)..=first;
            [false, true].into_iter().find_map(|may_be_short| {
                starts.clone().find_map(|start| {
                    let cells = Cells {
                        kinds: self.kinds.get(start..)?,
                        width,
                        heads: &[],
                    };
                    let rows = cells.widths(may_be_short)?;
                    let mut widths = vec![1; start];
                    widths.extend(rows);
                    self.is_whole_from(start, first).then_some(widths)
                })
            })
        })
    }

    /// Whether nothing of a table that begins at `start` is before it: no name whose number is missing.
    /// When a name stands before the `first` number, that must be the first there is, as otherwise it may
    /// belong to the next name.
    fn is_whole_from(self, start: usize, first: usize) -> bool {
        let above = self.kinds.iter().take(start).rev();
        let last = above.copied().find(|kind| *kind != Kind::Blank);
        let mut to_first = self.kinds.iter().take(first).skip(start);
        let is_first = self.texts.get(first).is_some_and(|text| {
            let school = value::school(text, false);
            value::number(text) == Some(1) || school.is_some_and(|school| school.number == 1)
        });
        last != Some(Kind::Name) && (is_first || to_first.all(|kind| *kind != Kind::Name))
    }
}

/// Lines that may be rows of `width` cells.
struct Cells<'a> {
    kinds: &'a [Kind],
    width: usize,
    /// The heads over the cells, or none.
    heads: &'a [Kind],
}

/// What the cells at one place of the rows are.
#[derive(Clone, Copy, Default)]
struct Column {
    numbers: usize,
    names: usize,
    words: usize,
    nobodies: usize,
    texts: usize,
}

impl Cells<'_> {
    /// The width of each row, when all of them have their numbers and names at the same places. The last
    /// row may be short (`may_be_short`), as blank cells at the end are often lost.
    fn widths(&self, may_be_short: bool) -> Option<Vec<usize>> {
        let last = |wanted: Kind| self.kinds.iter().rposition(|kind| *kind == wanted);
        let (last_name, last_number) = (last(Kind::Name), last(Kind::Number));
        let mut columns = vec![Column::default(); self.width];
        let (mut pupils, mut widths, mut shortest) = (0, Vec::new(), self.width);
        for (nth, row) in self.kinds.chunks(self.width).enumerate() {
            let at = Some(nth * self.width);
            let is_below = last_name < at;
            let first = row.iter().find(|kind| **kind != Kind::Blank);
            let is_total = first == Some(&Kind::Total);
            if is_below && !is_total && last_number < at {
                // Words below the table, in no form.
                break;
            }
            widths.push(row.len());
            if is_total {
                if is_below {
                    // Sums below it, which need not have the form of rows either.
                    break;
                }
                continue;
            }
            let is_heads = row
                .iter()
                .all(|kind| kind.is_head() || *kind == Kind::Blank);
            if first.is_none() || is_heads {
                continue;
            }
            shortest = row.len();
            pupils += 1;
            for (column, kind) in columns.iter_mut().zip(row) {
                column.add(*kind)?;
            }
        }
        let is_complete = shortest == self.width;
        ((is_complete || may_be_short) && self.holds(&columns, pupils, shortest)).then_some(widths)
    }

    /// Whether `columns` are those of a table of `pupils` rows, the last of them with `shortest` cells.
    fn holds(&self, columns: &[Column], pupils: usize, shortest: usize) -> bool {
        let has_heads = !self.heads.is_empty();
        let whole = || columns.iter().enumerate().take(shortest);
        let number = whole().find(|(_, column)| pupils > 0 && column.numbers == pupils);
        let is_name = |column: &Column| column.is_names() || (has_heads && column.may_be_names());
        let name = whole().find(|(_, column)| is_name(column));
        let (Some((number, _)), Some((name, _))) = (number, name) else {
            return false;
        };
        if !has_heads {
            let all: usize = columns.iter().map(|column| column.names).sum();
            // A name among other words is one that got out of its place.
            let is_mixed = columns
                .iter()
                .any(|column| column.names > 0 && !column.is_names());
            let with_number = columns.iter().filter(|column| column.numbers > 0).count();
            let with_name = columns.iter().filter(|column| column.is_names()).count();
            // Two numbers and two names in each row may be two rows that lack a cell.
            return !is_mixed
                && (pupils > 1 || all == 1)
                && (with_name < 2 || with_number < 2 || self.width == 2);
        }
        // What the heads say must be below them, in each block of several.
        let first = |is: fn(Role) -> bool| {
            let is_one = |kind: &Kind| matches!(kind, Kind::Head(role) if is(*role));
            self.heads.iter().position(is_one)
        };
        let is_number = |role: Role| matches!(role, Role::Number | Role::SchoolNumber);
        let is_as_said = self
            .heads
            .iter()
            .zip(columns)
            .all(|(head, column)| match head {
                Kind::Head(Role::Name) => column.may_be_names() || column.is_empty(),
                Kind::Head(role) if is_number(*role) => column.numbers > 0 || column.is_empty(),
                Kind::Head(_) => true,
                // No word for a column, but the first pupil, whose number is missing. With more rows than
                // one the others would not fit.
                _ => column.names == 0 || pupils > 1,
            });
        let has_number = first(is_number).is_none_or(|at| {
            at == number
                || columns
                    .get(at)
                    .is_some_and(|column| column.numbers == pupils)
        });
        is_as_said && has_number && first(|role| role == Role::Name) == Some(name)
    }
}

impl Column {
    /// `None` when numbers and texts are mixed, as they are when the rows are not whole.
    fn add(&mut self, kind: Kind) -> Option<()> {
        match kind {
            Kind::Blank => {}
            Kind::Number => self.numbers += 1,
            Kind::Name => self.names += 1,
            Kind::Words => self.words += 1,
            Kind::Nobody => self.nobodies += 1,
            Kind::Head(_) | Kind::Total | Kind::Other => self.texts += 1,
        }
        let has_text = self.in_place_of_name() + self.texts > 0;
        (self.numbers == 0 || !has_text).then_some(())
    }

    /// Cells that may be in the place of a name.
    fn in_place_of_name(&self) -> usize {
        self.names + self.words + self.nobodies
    }

    /// Whether names may be here, for a column that a head says to be of names.
    fn may_be_names(&self) -> bool {
        self.names + self.words > 0 && self.texts == 0
    }

    fn is_names(&self) -> bool {
        let all = self.in_place_of_name();
        let has_abroad = (self.names + self.words) * 10 >= all * 8 && self.names * 10 >= all * 3;
        self.names > 0 && self.texts == 0 && (self.names * 5 >= all * 3 || has_abroad)
    }

    fn is_empty(&self) -> bool {
        self.numbers + self.in_place_of_name() + self.texts == 0
    }
}
