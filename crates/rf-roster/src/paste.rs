//! Reading a class list that was pasted: from a school system, a spreadsheet, a word processor, a mail,
//! or typed by hand.
//!
//! [`read`] makes a table of the text and guesses what its columns are. The person sees both and may put
//! a column right; [`Table::drafts`] then makes classes of it. So what is guessed may be wrong, but
//! nothing may be lost in silence: each row that gives no pupil says why ([`Skipped`]).
//!
//! Two things are never guessed: a number, which stays as the list has it, and which name belongs to which
//! number. A paste whose cells came one in a line and do not fit together is not read at all.
//!
//! Phones, mails, birthdays and addresses show in the table and get into no draft, whatever a column is
//! taken for. So do the names of parents, unless the person says that their column is of something else.

mod apart;
mod cells;
mod columns;
mod draft;
mod told;
mod value;

use std::fmt;

use crate::key::tidy;

/// The most bytes of a paste. All pupils of a large school are a tenth of it.
const MOST_BYTES: usize = 1 << 20;
/// The most cells of a table, with the empty ones of its shorter rows.
const MOST_CELLS: usize = 500_000;
/// The most characters of a name and of a note.
pub const LONGEST: usize = 100;

/// What a column is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Number,
    Name,
    Grade,
    Room,
    /// Grade, room and number in one: `30215`.
    SchoolNumber,
    Note,
    /// What no list of a class needs, like a phone. It is taken into no draft.
    Private,
    None,
}

/// Why a row gives no pupil.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skipped {
    Head,
    Title,
    /// A sum, or the name of a teacher.
    Total,
    /// A number without a name.
    Empty,
    NoName,
}

#[derive(Clone)]
pub struct Row {
    pub cells: Vec<String>,
    /// `None` for a pupil.
    pub skipped: Option<Skipped>,
}

/// A paste in rows and columns. Each row has a cell for each column.
#[derive(Clone)]
pub struct Table {
    pub rows: Vec<Row>,
    pub roles: Vec<Role>,
    /// The name of the class, when a title tells it.
    pub title: Option<String>,
}

/// Why a paste gives no table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoTable {
    /// More than [`read`] takes.
    TooMuch,
    /// No name is in it, or it lies on its side, with the names in a row.
    Nothing,
    /// Its cells came one in a line, and the rows cannot be told.
    Apart,
}

/// A class as a paste says it, before it is kept.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Draft {
    /// Empty when nothing says it.
    pub name: String,
    pub grade: Option<u8>,
    pub room: Option<u8>,
    pub pupils: Vec<NewPupil>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct NewPupil {
    pub number: Option<u16>,
    pub name: String,
    pub note: String,
    pub left: bool,
}

/// The classes of a paste.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Drafts {
    pub classes: Vec<Draft>,
    /// Whether a class had no numbers and was given some, in the order of its rows.
    pub numbers_made: bool,
    /// The numbers that several pupils have, each with the place of their class in `classes`.
    pub twice: Vec<(usize, u16)>,
}

/// Makes a table of a pasted text and guesses what its columns are.
pub fn read(text: &str) -> Result<Table, NoTable> {
    if text.len() > MOST_BYTES {
        return Err(NoTable::TooMuch);
    }
    if text.contains('\t') {
        return read_rows(cells::split(text, '\t'));
    }
    let text = tidy(text);
    read_rows(cells::split(&text, cells::between(&text).unwrap_or('\t')))
}

/// The same for the cells of a file.
pub fn read_cells(rows: Vec<Vec<String>>) -> Result<Table, NoTable> {
    let bytes: usize = rows.iter().flatten().map(String::len).sum();
    if bytes > MOST_BYTES {
        return Err(NoTable::TooMuch);
    }
    read_rows(rows)
}

fn read_rows(mut rows: Vec<Vec<String>>) -> Result<Table, NoTable> {
    for cell in rows.iter_mut().flatten() {
        *cell = tidy(cell);
    }
    if filled_columns(&rows)
        .iter()
        .filter(|filled| **filled)
        .count()
        == 1
    {
        rows = in_one_column(rows)?;
    }
    let mut rows = columns::one_below_another(cells::take_apart(whole(rows)?));
    columns::with_family_names(&mut rows);
    if rows.is_empty() || is_on_its_side(&rows) {
        return Err(NoTable::Nothing);
    }
    let roles = columns::roles(&rows);
    let rows = rows.into_iter();
    let mut table = Table {
        rows: rows
            .map(|cells| Row {
                cells,
                skipped: None,
            })
            .collect(),
        roles,
        title: None,
    };
    table.sort_out();

    // A table whose columns could not be told is for the person, if there is a name in it at all.
    let has_name = |row: &Row| {
        let is_open = matches!(row.skipped, Some(Skipped::NoName | Skipped::Title));
        row.skipped.is_none()
            || (is_open && row.cells.iter().any(|cell| value::is_surely_name(cell)))
    };
    if table.rows.iter().any(has_name) {
        Ok(table)
    } else {
        Err(NoTable::Nothing)
    }
}

/// Which columns have anything in them.
fn filled_columns(rows: &[Vec<String>]) -> Vec<bool> {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut filled = vec![false; width];
    for row in rows {
        for (filled, cell) in filled.iter_mut().zip(row) {
            *filled |= !cell.is_empty();
        }
    }
    filled
}

/// The rows of a text without columns: pupils that are written one behind the other, or cells in a line
/// each.
fn in_one_column(rows: Vec<Vec<String>>) -> Result<Vec<Vec<String>>, NoTable> {
    let lines = rows.into_iter().map(|row| {
        let mut filled = row.into_iter().filter(|cell| !cell.is_empty());
        filled.next().unwrap_or_default()
    });
    let lines: Vec<String> = lines.collect();
    if cells::has_names_below_numbers(&lines) {
        return Err(NoTable::Nothing);
    }
    match apart::rows(cells::number_first(cells::one_a_line(lines))) {
        apart::Rows::Found(rows) => Ok(rows),
        apart::Rows::Whole(lines) => Ok(lines.into_iter().map(|line| vec![line]).collect()),
        apart::Rows::Apart => Err(NoTable::Apart),
    }
}

/// `rows` without those that say nothing (empty ones, and lines drawn with signs) and without empty
/// columns, each as long as the longest.
fn whole(mut rows: Vec<Vec<String>>) -> Result<Vec<Vec<String>>, NoTable> {
    rows.retain(|row| row.iter().any(|cell| cell.contains(char::is_alphanumeric)));
    let filled = filled_columns(&rows);
    let width = filled.iter().filter(|filled| **filled).count();
    // A long row among many short ones: little as a text, and the square of it as a table.
    if rows.len().saturating_mul(width) > MOST_CELLS {
        return Err(NoTable::TooMuch);
    }
    let rows = rows.into_iter().map(|row| {
        let cells = row.into_iter().zip(&filled).filter(|(_, filled)| **filled);
        let mut cells: Vec<String> = cells.map(|(cell, _)| cell).collect();
        cells.resize(width, String::new());
        cells
    });
    Ok(rows.collect())
}

/// Whether the names are in rows, below rows of their numbers. To read it the other way would be a guess
/// about all of it.
fn is_on_its_side(rows: &[Vec<String>]) -> bool {
    let is_number = |cell: &String| value::number(cell).is_some();
    let is_name = |cell: &String| value::is_surely_name(cell);
    let mut is_found = false;
    for (above, below) in rows.iter().zip(rows.iter().skip(1)) {
        let numbers = above.iter().filter(|cell| is_number(cell)).count();
        if numbers > 0 && above.iter().any(is_name) {
            // A row with both, as a list has them.
            return false;
        }
        let pairs = above.iter().zip(below);
        let pairs = pairs
            .filter(|(above, below)| is_number(above) && is_name(below))
            .count();
        is_found |= pairs > 1 && !below.iter().any(is_number);
    }
    is_found
}

impl Table {
    /// Says anew which rows give a pupil and what the title is, after a role was changed.
    pub fn sort_out(&mut self) {
        draft::sort_out(self);
    }

    /// The classes, for the roles as they now are.
    pub fn drafts(&self) -> Drafts {
        draft::drafts(self)
    }
}

/// Tells numbers of things, never what is in the cells.
impl fmt::Debug for Row {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Row")
            .field("cells", &self.cells.len())
            .field("skipped", &self.skipped)
            .finish()
    }
}

/// Tells numbers of things, never what is in the cells.
impl fmt::Debug for Table {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Table")
            .field("rows", &self.rows)
            .field("roles", &self.roles)
            .field("has_title", &self.title.is_some())
            .finish()
    }
}

/// Tells numbers of things, never a name.
impl fmt::Debug for Draft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Draft")
            .field("pupils", &self.pupils.len())
            .finish_non_exhaustive()
    }
}

/// Tells numbers of things, never a name or a number of a pupil.
impl fmt::Debug for NewPupil {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewPupil")
            .field("left", &self.left)
            .finish_non_exhaustive()
    }
}

/// Tells numbers of things, never a name.
impl fmt::Debug for Drafts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Drafts")
            .field("classes", &self.classes)
            .field("numbers_made", &self.numbers_made)
            .field("twice", &self.twice.len())
            .finish()
    }
}
