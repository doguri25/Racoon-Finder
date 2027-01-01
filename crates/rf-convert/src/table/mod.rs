//! Tables: CSV, TSV and workbooks.
//!
//! A workbook is a zip of XML files. The little of it that a table needs is written here ([`sheet`]),
//! and the little that is shown of one is read here ([`book`], [`format`](mod@format)).

pub(crate) mod book;
mod format;
mod sheet;
#[cfg(test)]
mod tests;
mod text;

use std::borrow::Cow;
use std::io::Write;

use crate::work::Work;
use crate::{Kind, Made, NotMade, What, whole};
pub(crate) use book::hides_some;
use text::Rows;

/// The most bytes of a source.
const LARGEST: u64 = 256 * 1024 * 1024;
/// The most rows and columns of a sheet, in every program that opens one.
const ROWS: usize = 1_048_576;
const COLUMNS: usize = 16_384;
/// How many rows are read between two looks whether the task goes on.
const OFTEN: usize = 1024;
/// What tells a program that a text is UTF-8.
const MARK: &str = "\u{feff}";

pub(crate) fn make(work: &mut Work<'_>) -> Result<Vec<Made>, NotMade> {
    whole::checkpoint(work)?;
    match (work.kind, work.what) {
        (Kind::Workbook, What::Csv) => book::made(work),
        (Kind::Table, What::Csv | What::Xlsx) => {
            let bytes = whole::bytes(work, 0, LARGEST)?;
            let (text, is_whole) = text::decoded(bytes)?;
            if text.trim().is_empty() {
                return Err(NotMade::Nothing);
            }
            whole::checkpoint(work)?;
            let end = work.source().extension();
            let tabs = end.is_some_and(|end| end.eq_ignore_ascii_case("tsv"));
            let rows = || Rows::of(&text, tabs);
            let mut made = if *work.what == What::Csv {
                csv(work, rows())
            } else {
                sheet::made(work, rows)
            }?;
            for made in &mut made {
                made.is_partial = !is_whole;
            }
            Ok(made)
        }
        _ => Err(NotMade::Broken),
    }
}

/// The same table as programs for workbooks read it at once.
fn csv(work: &mut Work<'_>, mut rows: Rows<'_>) -> Result<Vec<Made>, NotMade> {
    let mut row = Vec::new();
    let name = work.named(".csv");
    let mut files = whole::Files::default();
    let path = work.place(&name);
    files.file(work, path.clone(), |work, file| {
        let mut count = 0;
        put(file, MARK)?;
        while rows.read(&mut row) {
            count += 1;
            check(count, row.len())?;
            if count % OFTEN == 0 {
                whole::checkpoint(work)?;
                (work.tell)(rows.share());
            }
            put_row(file, &row)?;
        }
        Ok(())
    })?;
    files.keep();
    Ok(vec![Made::new(path, name)])
}

/// Whether a sheet has so many rows, and so many columns.
fn check(rows: usize, columns: usize) -> Result<(), NotMade> {
    if rows > ROWS || columns > COLUMNS {
        return Err(NotMade::TooLarge);
    }
    Ok(())
}

/// Writes `row` as a line of a CSV file. What is in quotes is only what has to be.
fn put_row(file: &mut impl Write, row: &[Cow<'_, str>]) -> Result<(), NotMade> {
    for (index, cell) in row.iter().enumerate() {
        if index > 0 {
            put(file, ",")?;
        }
        if cell.contains([',', '"', '\n', '\r']) {
            put(file, "\"")?;
            put(file, &cell.replace('"', "\"\""))?;
            put(file, "\"")?;
        } else {
            put(file, cell)?;
        }
    }
    put(file, "\r\n")
}

fn put(file: &mut impl Write, text: &str) -> Result<(), NotMade> {
    Ok(file.write_all(text.as_bytes())?)
}
