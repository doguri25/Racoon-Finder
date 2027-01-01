//! Which column is what: by the words over them, and by what is in them where there are none.

use std::collections::HashSet;

use super::told::Room;
use super::{MOST_CELLS, Role, told, value};
use crate::key::{is_family as is_family_name, is_hangul, shown};
use crate::words::WORDS;

/// What is counted of a column.
#[derive(Default)]
struct Column {
    filled: usize,
    sure_names: usize,
    names: usize,
    capital_names: usize,
    different: usize,
    numbers: usize,
    last_number: Option<u16>,
    /// How many numbers followed another one, and how many of them were higher and lower.
    steps: usize,
    higher: usize,
    lower: usize,
    highest: u16,
    lowest: u16,
    school_numbers: usize,
    grades: usize,
    rooms: usize,
    contacts: usize,
    has_left: bool,
}

impl Column {
    fn of(rows: &[&[String]], at: usize) -> Column {
        let mut column = Column {
            lowest: u16::MAX,
            ..Column::default()
        };
        let mut different = HashSet::new();
        for cell in rows.iter().filter_map(|row| row.get(at)) {
            if !cell.is_empty() {
                column.add(cell);
                different.insert(cell.as_str());
            }
        }
        column.different = different.len();
        column
    }

    fn add(&mut self, cell: &str) {
        self.filled += 1;
        if let Some(number) = value::number(cell) {
            self.numbers += 1;
            if let Some(last) = self.last_number.replace(number) {
                self.steps += 1;
                self.higher += usize::from(number > last);
                self.lower += usize::from(number < last);
            }
            self.highest = self.highest.max(number);
            self.lowest = self.lowest.min(number);
            return;
        }
        self.school_numbers += usize::from(value::school(cell, false).is_some());
        if let Some(named) = value::name(cell) {
            self.names += 1;
            self.sure_names += usize::from(value::is_sure(&named.name));
            self.capital_names += usize::from(value::is_capital(&named.name));
        } else {
            // A phone beside a name makes no column of phones.
            self.contacts += usize::from(value::is_contact(cell) || value::is_day(cell));
        }
        let told = told::told(cell);
        self.rooms += usize::from(told.room.is_some());
        self.grades += usize::from(told.room.is_none() && told.grade.is_some());
        self.has_left |= value::is_left(cell);
    }

    /// Whether `some` are at least `of_ten` tenths of the cells.
    fn is_mostly(&self, some: usize, of_ten: usize) -> bool {
        self.filled > 0 && some * 10 >= self.filled * of_ten
    }

    fn is_names(&self) -> bool {
        let is_sure = self.is_mostly(self.sure_names, 6);
        let has_abroad = self.is_mostly(self.names, 8) && self.is_mostly(self.sure_names, 3);
        // A class of which nobody has a Korean name.
        let is_capital = self.is_mostly(self.capital_names, 9);
        (is_sure || has_abroad || is_capital) && self.is_mostly(self.different, 5)
    }

    fn is_numbers(&self) -> bool {
        self.is_mostly(self.numbers, 6) && (self.is_rising() || self.is_mostly(self.different, 6))
    }

    fn is_rising(&self) -> bool {
        // Some numbers may be given twice, but there are more of them than rooms in a grade.
        let has_no_fall = self.lower == 0 && self.different * 3 > self.filled;
        self.higher * 10 >= self.steps * 6 || has_no_fall
    }

    /// Numbers that go up by all steps and leave few out, as marks and sizes hardly ever do.
    fn is_counting(&self) -> bool {
        let range = usize::from(self.highest.saturating_sub(self.lowest));
        self.is_mostly(self.numbers, 9) && self.higher == self.steps && range <= self.filled * 2
    }

    fn is_school_numbers(&self) -> bool {
        self.is_mostly(self.school_numbers, 8) && self.is_mostly(self.different, 8)
    }

    /// Whether the same few cells come again and again, as grades and rooms do.
    fn is_constant(&self) -> bool {
        self.different == 1 || self.different * 2 <= self.filled
    }
}

/// Rows, and which of them hold the words over the columns.
struct Sheet<'a> {
    rows: &'a [Vec<String>],
    heads: Vec<usize>,
    /// The first of those that are over the pupils.
    main: Option<usize>,
}

impl<'a> Sheet<'a> {
    fn new(rows: &'a [Vec<String>]) -> Sheet<'a> {
        let heads = rows.iter().enumerate();
        let heads = heads.filter(|(_, row)| told::is_head(row));
        let heads: Vec<usize> = heads.map(|(at, _)| at).collect();
        let has_name = |at: usize| {
            let row = rows.get(at).filter(|_| heads.binary_search(&at).is_ok());
            row.is_some_and(|row| row.iter().any(|cell| told::is_name_head(cell)))
        };
        // A small table above the list has heads of its own (`학년 반 담임`). The word may also be in the
        // second row of two.
        let mut firsts = heads.iter().copied();
        let main = firsts.find(|at| has_name(*at) || has_name(at + 1));
        Sheet {
            rows,
            main: main.or(heads.first().copied()),
            heads,
        }
    }

    fn width(&self) -> usize {
        self.rows.first().map_or(0, Vec::len)
    }

    /// The heads, each with its place.
    fn heads(&self) -> impl Iterator<Item = (usize, &'a Vec<String>)> {
        self.heads
            .iter()
            .filter_map(|at| Some((*at, self.rows.get(*at)?)))
    }

    /// What is in the columns beside the pupils: without heads and sums, and without titles, which are
    /// one cell alone.
    fn columns(&self) -> Vec<Column> {
        let is_body = |row: &[String]| {
            let filled = row.iter().filter(|cell| !cell.is_empty());
            let is_title = if row.len() > 1 {
                filled.clone().count() < 2
                    && filled.clone().all(|cell| value::number(cell).is_none())
            } else {
                filled.clone().any(|cell| told::told(cell).is_class())
            };
            !is_title && !told::is_total(row)
        };
        let first = self.main.map_or(0, |at| at + 1);
        let rows = self.rows.iter().enumerate().skip(first);
        let rows = rows.filter(|(at, _)| self.heads.binary_search(at).is_err());
        let all: Vec<&[String]> = rows.map(|(_, row)| row.as_slice()).collect();
        let body: Vec<&[String]> = all.iter().copied().filter(|row| is_body(row)).collect();
        let rows = if body.is_empty() { &all } else { &body };
        (0..self.width()).map(|at| Column::of(rows, at)).collect()
    }

    /// The names when they and nothing else are in all columns, but for a word before them in each row
    /// (`1모둠`). Of two columns the second may be of parents, unless each has a class over it.
    fn only_names(&self) -> Option<OnlyNames> {
        if self.width() < 2 || !self.heads.is_empty() {
            return None;
        }
        let columns = self.columns();
        let from = columns.iter().position(Column::is_names)?;
        let names = columns.get(from..)?;
        let has_word = from == 0 || (from == 1 && columns.first()?.numbers == 0);
        if !has_word || !names.iter().all(Column::is_names) {
            return None;
        }
        let is_class = |cell: &&String| told::told(cell).is_class() && !value::is_surely_name(cell);
        let mut rows = self.rows.iter();
        let is_down = rows.any(|row| row.iter().skip(from).filter(is_class).count() > 1);
        (is_down || names.len() > 2).then_some(OnlyNames { from, is_down })
    }

    /// What the words over the columns say. There may be several rows of them: one below the other, and
    /// again on each page.
    fn by_heads(&self) -> Vec<Option<Role>> {
        let mut found: Vec<Option<(Role, usize)>> = vec![None; self.width()];
        let mut is_private = vec![false; self.width()];
        for (nth, (head, row)) in self.heads().enumerate() {
            let below = self.heads.get(nth + 1).filter(|next| **next == head + 1);
            let below = below.and_then(|at| self.rows.get(*at));
            let mut over = None;
            for (at, cell) in row.iter().enumerate() {
                let own = told::head(cell);
                if !cell.is_empty() {
                    over = own;
                }
                // A head over several columns is in the first of them, and each has one of its own below.
                let lower = below
                    .and_then(|below| below.get(at))
                    .filter(|cell| !cell.is_empty());
                let role = match lower {
                    Some(lower) => told::head(lower).or(over),
                    None => own,
                };
                let mut both = [own, role].into_iter().flatten();
                if let Some(private) = is_private.get_mut(at) {
                    *private |= both.any(|(role, _)| role == Role::Private);
                }
                if let Some(found) = found.get_mut(at).filter(|_| self.main == Some(head)) {
                    *found = role;
                }
            }
        }
        let mut roles = only_best(&found);
        for (role, is_private) in roles.iter_mut().zip(is_private) {
            if is_private {
                *role = Some(Role::Private);
            }
        }
        roles
    }
}

/// Names in several columns without numbers: a plan of the seats, a list of groups, or a class in each
/// column.
struct OnlyNames {
    /// The first column of them.
    from: usize,
    /// Whether they are read down, as the classes are over the columns, and not from left to right.
    is_down: bool,
}

impl OnlyNames {
    /// Each name in a row of its own, and so each title.
    fn one_a_row(&self, rows: Vec<Vec<String>>) -> Vec<Vec<String>> {
        let is_title = |row: &[String]| row.iter().filter(|cell| !cell.is_empty()).count() < 2;
        let mut cells: Vec<(usize, String)> = Vec::new();
        for row in rows {
            let from = if is_title(&row) { 0 } else { self.from };
            cells.extend(row.into_iter().enumerate().skip(from));
        }
        if self.is_down {
            // A sort that keeps the order of the rows.
            cells.sort_by_key(|(column, _)| *column);
        }
        let cells = cells.into_iter().map(|(_, cell)| cell);
        cells
            .filter(|cell| !cell.is_empty())
            .map(|cell| vec![cell])
            .collect()
    }
}

/// The roles that one column has at the most.
const SINGLE: [Role; 5] = [
    Role::Number,
    Role::Name,
    Role::Grade,
    Role::Room,
    Role::SchoolNumber,
];

/// Of several columns for one thing the one whose word counts most; the others are known and not wanted.
fn only_best(found: &[Option<(Role, usize)>]) -> Vec<Option<Role>> {
    let best = SINGLE.map(|role| {
        let found = found.iter().enumerate();
        let same = found.filter_map(|(at, found)| {
            let (other, rank) = (*found)?;
            (other == role).then_some((rank, at))
        });
        same.min().map(|(_, at)| at)
    });
    let roles = found.iter().enumerate();
    roles
        .map(|(at, found)| {
            let (role, _) = (*found)?;
            let is_wanted = !SINGLE.contains(&role) || best.contains(&Some(at));
            Some(if is_wanted { role } else { Role::None })
        })
        .collect()
}

/// What the columns of `rows` are.
pub(super) fn roles(rows: &[Vec<String>]) -> Vec<Role> {
    let sheet = Sheet::new(rows);
    let columns = sheet.columns();
    let mut roles = sheet.by_heads();
    let has_heads = roles.iter().any(Option::is_some);
    for (role, column) in roles.iter_mut().zip(&columns) {
        let is_private = column.contacts * 2 >= column.filled && column.contacts > 0;
        *role = match *role {
            Some(Role::Note) if column.contacts * 2 > column.filled => Some(Role::Private),
            Some(Role::None) | None if is_private => Some(Role::Private),
            // Some call the whole school number a number.
            Some(Role::Number) if column.is_mostly(column.school_numbers, 6) => {
                Some(Role::SchoolNumber)
            }
            other => other,
        };
    }
    name_by_cells(&mut roles, &columns);
    number_by_cells(&mut roles, &columns, |at| {
        let mut heads = sheet.heads();
        heads.any(|(_, row)| row.get(at).is_some_and(|cell| !cell.is_empty()))
    });
    if !has_heads {
        class_by_cells(&mut roles, &columns);
    }
    one_number(&mut roles, rows);
    for (role, column) in roles.iter_mut().zip(&columns) {
        // Names with such a word beside one of them are still those of parents, and no notes.
        if role.is_none() && column.has_left && !column.is_names() {
            *role = Some(Role::Note);
        }
    }
    let roles = roles.into_iter();
    roles.map(|role| role.unwrap_or(Role::None)).collect()
}

fn has(roles: &[Option<Role>], role: Role) -> bool {
    roles.contains(&Some(role))
}

/// The column of the names when no word says which it is: the first one that is full of them. Those behind
/// it are of parents, or of teachers.
fn name_by_cells(roles: &mut [Option<Role>], columns: &[Column]) {
    if !has(roles, Role::Name) {
        let mut free = roles
            .iter_mut()
            .zip(columns)
            .filter(|(role, _)| role.is_none());
        if let Some((role, _)) = free.find(|(_, column)| column.is_names()) {
            *role = Some(Role::Name);
        }
    }
}

/// The column of the numbers: the nearest one before the names, as a number that counts the whole list
/// may stand further off; or one behind them that goes up all the way.
fn number_by_cells(
    roles: &mut [Option<Role>],
    columns: &[Column],
    has_head: impl Fn(usize) -> bool,
) {
    let Some(name) = roles.iter().position(|role| *role == Some(Role::Name)) else {
        return;
    };
    let is_free = |at: &usize| roles.get(*at).is_some_and(Option::is_none);
    let is = |at: usize, is: fn(&Column) -> bool| columns.get(at).is_some_and(is);
    let before = || (0..name).rev().filter(is_free);
    let behind = || (name + 1..columns.len()).filter(is_free);
    if !has(roles, Role::SchoolNumber) && !has(roles, Role::Number) {
        let school = before()
            .chain(behind())
            .find(|at| is(*at, Column::is_school_numbers));
        // A word nobody knows over numbers is more likely a size or a mark, unless they count.
        let number = before().find(|at| {
            let is_open = !has_head(*at) || is(*at, Column::is_counting);
            is_open && is(*at, Column::is_numbers)
        });
        let number =
            number.or_else(|| behind().find(|at| !has_head(*at) && is(*at, Column::is_counting)));
        for (at, role) in [(school, Role::SchoolNumber), (number, Role::Number)] {
            if let Some(role_at) = at.and_then(|at| roles.get_mut(at)) {
                *role_at = Some(role);
            }
        }
    }
}

/// Grade and room in a table without heads: by the words in the cells, or as numbers before that of the
/// pupil that are the same for many.
fn class_by_cells(roles: &mut [Option<Role>], columns: &[Column]) {
    for (role, column) in roles.iter_mut().zip(columns) {
        if role.is_none() && column.is_constant() {
            if column.is_mostly(column.rooms, 6) {
                *role = Some(Role::Room);
            } else if column.is_mostly(column.grades, 6) {
                *role = Some(Role::Grade);
            }
        }
    }
    if has(roles, Role::Room) || has(roles, Role::Grade) {
        return;
    }
    let name = roles.iter().position(|role| *role == Some(Role::Name));
    let before = roles.iter_mut().zip(columns).take(name.unwrap_or(0)).rev();
    let mut numbers = before.filter(|(role, column)| {
        let is_class = column.is_constant() && u32::from(column.highest) <= value::MOST_ROOMS;
        role.is_none() && column.is_mostly(column.numbers, 6) && is_class
    });
    match (numbers.next(), numbers.next()) {
        (Some((room, _)), Some((grade, _))) => {
            *room = Some(Role::Room);
            *grade = Some(Role::Grade);
        }
        (Some((room, column)), None) if column.different > 1 => *room = Some(Role::Room),
        _ => {}
    }
}

/// Leaves one of two columns that give a pupil different numbers, as a number that only counts the list
/// (`연번`) would be taken for that in the class. It is the school number that stays, unless it is of
/// another class than the columns of grade and room say: then it is that of an earlier year.
fn one_number(roles: &mut [Option<Role>], rows: &[Vec<String>]) {
    let at = |role: Role| roles.iter().position(|other| *other == Some(role));
    let (Some(number), Some(school)) = (at(Role::Number), at(Role::SchoolNumber)) else {
        return;
    };
    let (grade, room) = (at(Role::Grade), at(Role::Room));
    let (mut all, mut others, mut is_different) = (0, 0, false);
    for row in rows {
        let cell = |at: Option<usize>| at.and_then(|at| row.get(at)).map_or("", String::as_str);
        let Some(of_school) = value::school(cell(Some(school)), true) else {
            continue;
        };
        all += 1;
        is_different |= value::number(cell(Some(number))).is_some_and(|it| it != of_school.number);
        let grade = told::grade(cell(grade)).zip(of_school.grade);
        let room = told::room(cell(room)).room;
        let is_other = grade.is_some_and(|(one, other)| one != other)
            || room.is_some_and(|room| room != Room::Number(of_school.room));
        others += usize::from(is_other);
    }
    let out = if others * 2 > all { school } else { number };
    if let Some(role) = roles.get_mut(out).filter(|_| is_different) {
        *role = Some(Role::None);
    }
}

/// Puts the family name that has a column of its own (`성`, `이름`) before the rest of the name.
pub(super) fn with_family_names(rows: &mut [Vec<String>]) {
    let is_family = |cell: &String| WORDS.family_heads.contains(&*value::bare(cell));
    let heads = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| told::is_head(row));
    let found = heads.filter_map(|(at, row)| {
        let mut pairs = row.iter().zip(row.iter().skip(1));
        Some((
            at,
            pairs.position(|(one, two)| is_family(one) && told::is_name_head(two))?,
        ))
    });
    let Some((head, family)) = found.min() else {
        return;
    };
    let below = || rows.iter().skip(head + 1).filter_map(|row| row.get(family));
    let of_family = below().filter(|cell| is_hangul(cell) && is_family_name(cell));
    // The same word is over a column of the sex.
    let is_sex = below().all(|cell| cell.is_empty() || WORDS.sex.contains(cell.as_str()));
    let filled = below().filter(|cell| !cell.is_empty()).count();
    if is_sex || of_family.count() * 2 < filled {
        return;
    }
    let below = rows.iter_mut().skip(head + 1);
    // In a sum by all of its words, as some of them are family names too (`남`, `계`).
    for row in below.filter(|row| !told::is_head(row) && !told::is_total(row)) {
        if let Some([family, name]) = row.get_mut(family..family + 2)
            && !name.is_empty()
        {
            let whole = shown(&format!("{family} {name}"));
            *name = whole;
            family.clear();
        }
    }
}

/// Puts blocks that stand side by side below one another, from left to right, so that there is one column
/// for each thing. Titles and heads go with their block.
pub(super) fn one_below_another(rows: Vec<Vec<String>>) -> Vec<Vec<String>> {
    let sheet = Sheet::new(&rows);
    if let Some(names) = sheet.only_names() {
        return names.one_a_row(rows);
    }
    let Some(blocks) = blocks(&sheet) else {
        return rows;
    };
    let Some(first) = blocks.first() else {
        return rows;
    };
    let width = blocks
        .iter()
        .map(|block| block.end - block.start)
        .max()
        .unwrap_or(0);
    // Many blocks beside a wide one would fill the memory. No list is like that.
    if rows
        .len()
        .saturating_mul(blocks.len())
        .saturating_mul(width)
        > MOST_CELLS
    {
        return rows;
    }
    let target = (
        first.number.map(|at| at - first.start),
        first.name - first.start,
    );
    let mut below = Vec::with_capacity(rows.len() * blocks.len());
    for block in &blocks {
        let places = block.places(width, target);
        for row in &rows {
            let mut cells = vec![String::new(); width];
            let part = row.iter().skip(block.start).take(block.end - block.start);
            for (cell, place) in part.zip(&places) {
                if let Some(to) = cells.get_mut(*place) {
                    cell.clone_into(to);
                }
            }
            if cells.iter().any(|cell| !cell.is_empty()) {
                below.push(cells);
            }
        }
    }
    below
}

/// Columns that are a list by themselves.
struct Block {
    start: usize,
    end: usize,
    number: Option<usize>,
    name: usize,
}

impl Block {
    /// A block for each name of `roles`, with the number that is on the same side of it as that of the first.
    fn all(roles: &[Option<Role>]) -> Vec<Block> {
        let is_number = |at: &usize| matches!(roles[*at], Some(Role::Number | Role::SchoolNumber));
        let names = (0..roles.len()).filter(|at| roles[*at] == Some(Role::Name));
        let names: Vec<usize> = names.collect();
        let number_before = |name: usize, from: usize| (from..name).rev().find(is_number);
        let is_first = names
            .first()
            .is_some_and(|name| number_before(*name, 0).is_some());
        let mut blocks: Vec<Block> = Vec::new();
        for (at, name) in names.iter().copied().enumerate() {
            let from = blocks.last().map_or(0, |last| last.name + 1);
            let to = names.get(at + 1).copied().unwrap_or(roles.len());
            let number = if is_first {
                number_before(name, from)
            } else {
                (name + 1..to).find(is_number)
            };
            let mut start = number.filter(|_| is_first).unwrap_or(name);
            // Grade and room before the number.
            while let Some(before) = start
                .checked_sub(1)
                .filter(|before| is_first && *before >= from)
            {
                if !matches!(roles[before], Some(Role::Grade | Role::Room)) {
                    break;
                }
                start = before;
            }
            blocks.push(Block {
                start,
                end: to,
                number,
                name,
            });
        }
        blocks
    }

    /// To which column each of this block goes, so that numbers and names come below those of the first
    /// block (`target`), and all others keep their order.
    fn places(&self, width: usize, target: (Option<usize>, usize)) -> Vec<usize> {
        let (number, name) = target;
        let taken =
            |at: &usize| *at != name && Some(*at) != number.filter(|_| self.number.is_some());
        let mut free = (0..width).filter(taken);
        (self.start..self.end)
            .map(|at| {
                if at == self.name {
                    name
                } else if let (true, Some(number)) = (Some(at) == self.number, number) {
                    number
                } else {
                    free.next().unwrap_or(width)
                }
            })
            .collect()
    }
}

/// The blocks of a table that has several.
fn blocks(sheet: &Sheet<'_>) -> Option<Vec<Block>> {
    let heads = sheet.heads().map(|(_, row)| {
        let roles = row
            .iter()
            .map(|cell| told::head(cell).map(|(role, _)| role));
        roles.collect::<Vec<Option<Role>>>()
    });
    let names = |roles: &[Option<Role>]| {
        let names = roles.iter().filter(|role| **role == Some(Role::Name));
        names.count()
    };
    let heads = heads.max_by_key(|roles| names(roles));
    let roles = heads.clone().unwrap_or_else(|| {
        let role = |column: &Column| {
            let is_number = column.is_numbers() || column.is_school_numbers();
            let is_name = column.is_names().then_some(Role::Name);
            if is_number {
                Some(Role::Number)
            } else {
                is_name
            }
        };
        sheet.columns().iter().map(role).collect()
    });
    let mut blocks = Block::all(&roles);
    // Only a head says that names without a number are pupils too.
    if heads.is_none() {
        blocks.retain(|block| block.number.is_some());
    }
    let with_number = blocks.iter().filter(|block| block.number.is_some()).count();
    // When they are not all alike, the further names are those of somebody else.
    if blocks.len() < 2 || (with_number != 0 && with_number != blocks.len()) {
        return None;
    }
    // What is before the first one belongs to it, and each goes on to the next.
    if let Some(first) = blocks.first_mut() {
        first.start = 0;
    }
    let ends = blocks
        .iter()
        .skip(1)
        .map(|block| block.start)
        .chain([sheet.width()]);
    let ends: Vec<usize> = ends.collect();
    for (block, end) in blocks.iter_mut().zip(ends) {
        block.end = end;
    }
    Some(blocks)
}
