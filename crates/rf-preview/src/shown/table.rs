//! A list of values as a table (RFC 4180, and what programs make of it): what stands between two
//! cells is found out, a cell between quotes may hold it and line breaks.

use super::wide;

/// The most rows and columns of a table.
pub const MOST_ROWS: usize = 200;
pub const MOST_COLUMNS: usize = 30;
/// The most letters of a cell.
const LONGEST: usize = 200;
/// How many rows tell what stands between two cells.
const LOOK: usize = 20;
/// The widest column, in letters.
const WIDEST: usize = 40;

/// The first rows of a table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    /// Each has as many cells as [`Table::widths`].
    pub rows: Vec<Vec<String>>,
    /// How wide each column is, in letters that are 0.6 as wide as high; one of Korean counts as
    /// two.
    pub widths: Vec<u16>,
    /// There are more rows or columns than these.
    pub more: bool,
}

/// The table in `text`, or in its first part when it is not `whole`; none when its lines do not
/// have the same cells.
pub(super) fn read(text: &str, whole: bool) -> Option<Table> {
    // A quote that is never closed is a letter: everything after it would be one cell.
    let are_closed = |between: char| {
        let mut rows = Rows::new(text, between, true);
        rows.by_ref().take(MOST_ROWS + 1).for_each(drop);
        !(whole && rows.open)
    };
    let (_, between, quotes) = [',', '\t', ';', '|']
        .into_iter()
        .filter_map(|between| {
            let quotes = are_closed(between);
            Some((agreement(text, between, quotes)?, between, quotes))
        })
        .reduce(|best, next| if next.0 > best.0 { next } else { best })?;
    let mut rows = Rows::new(text, between, quotes);
    let mut read: Vec<Vec<String>> = rows.by_ref().take(MOST_ROWS + 1).collect();
    let mut more = !whole || read.len() > MOST_ROWS;
    // The last one is cut where the text is.
    if !whole && read.len() > 1 && read.len() <= MOST_ROWS {
        read.pop();
    }
    read.truncate(MOST_ROWS);
    let columns = read.iter().map(Vec::len).max()?;
    more |= columns > MOST_COLUMNS;
    let columns = columns.min(MOST_COLUMNS);
    for row in &mut read {
        row.resize(columns, String::new());
    }
    let widest = |column: usize| {
        let cells = read.iter().enumerate();
        let cells = cells.map(|(at, row)| room(&row[column], at == 0));
        let widest = cells.max().unwrap_or_default().clamp(2, WIDEST);
        u16::try_from(widest).unwrap_or(u16::MAX)
    };
    let widths = (0..columns).map(widest).collect();
    Some(Table {
        rows: read,
        widths,
        more,
    })
}

/// How many letters of 0.6 of its height `cell` has room in, in a font whose letters are not all
/// as wide; a title is bold.
fn room(cell: &str, titles: bool) -> usize {
    let bold = if titles { 12 } else { 0 };
    let hundredths = |letter: char| match letter {
        'M' | 'W' | 'm' | '@' | '%' => 100 + bold,
        'A'..='Z' | 'w' | '&' => 80 + bold,
        letter if wide(letter) == 1 => 60 + bold / 2,
        letter => 60 * wide(letter),
    };
    let all: usize = cell.chars().map(hundredths).sum();
    all.div_ceil(60)
}

/// How well `between` parts the first rows: how many of a hundred have the same number of cells,
/// and that number. None when it parts too few.
fn agreement(text: &str, between: char, quotes: bool) -> Option<(usize, usize)> {
    let rows = Rows::new(text, between, quotes);
    let cells: Vec<usize> = rows.take(LOOK).map(|row| row.len()).collect();
    let same = |count: usize| cells.iter().filter(|it| **it == count).count();
    let (alike, count) = cells
        .iter()
        .filter(|count| **count > 1)
        .map(|count| (same(*count), *count))
        .max()?;
    let share = alike * 100 / cells.len();
    (share >= 60).then_some((share, count))
}

/// The rows of a text, without those that hold nothing.
struct Rows<'a> {
    text: &'a str,
    between: char,
    /// A cell may be between quotes.
    quotes: bool,
    /// The last one ended within quotes.
    open: bool,
}

impl<'a> Rows<'a> {
    fn new(text: &'a str, between: char, quotes: bool) -> Rows<'a> {
        Rows {
            text,
            between,
            quotes,
            open: false,
        }
    }

    /// The next cell, and whether its row goes on.
    fn cell(&mut self) -> (String, bool) {
        let mut cell = String::new();
        let mut letters = 0;
        let mut put = |letter: char| {
            letters += 1;
            match letter {
                '\r' => {}
                _ if letters > LONGEST => {}
                '\n' | '\t' => cell.push(' '),
                _ => cell.push(letter),
            }
        };
        let mut rest = self.text;
        if let Some(quoted) = rest.strip_prefix('"').filter(|_| self.quotes) {
            rest = quoted;
            loop {
                let end = rest.find('"').unwrap_or(rest.len());
                rest[..end].chars().for_each(&mut put);
                let Some(after) = rest.get(end + 1..) else {
                    self.open = true;
                    self.text = "";
                    return (cell, false);
                };
                rest = after;
                let Some(after) = rest.strip_prefix('"') else {
                    break;
                };
                put('"');
                rest = after;
            }
        }
        let ends = [self.between, '\n'];
        let end = rest.find(ends).unwrap_or(rest.len());
        rest[..end].chars().for_each(put);
        let goes_on = rest[end..].starts_with(self.between);
        self.text = rest.get(end + 1..).unwrap_or_default();
        if letters > LONGEST {
            cell.push('…');
        }
        (cell, goes_on)
    }
}

impl Iterator for Rows<'_> {
    type Item = Vec<String>;

    fn next(&mut self) -> Option<Vec<String>> {
        while !self.text.is_empty() {
            let mut row = Vec::new();
            loop {
                let (cell, goes_on) = self.cell();
                // One more than there may be tells that there are more.
                if row.len() <= MOST_COLUMNS {
                    row.push(cell);
                }
                if !goes_on {
                    break;
                }
            }
            if row.iter().any(|cell| !cell.trim().is_empty()) {
                return Some(row);
            }
        }
        None
    }
}
