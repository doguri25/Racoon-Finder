//! What is written in the cells of a workbook.

use std::ops::ControlFlow;

use quick_xml::events::Event;
use rf_vfs::CancelToken;

use super::flow::Flow;
use super::office::{Drawn, Leaves, diagram, drawn, of_kind};
use super::{Gathered, Place, margins};
use crate::NotMade;
use crate::parts::{Parts, add, said};
use crate::table::book::{
    MACROS, Row, Shared, Sheet, Sheets, Watch, book, is_out_of_sight, read_sheet,
};
use crate::whole::going;

/// The most empty rows and columns that are kept between two cells. A file may say any number.
const ROWS: usize = 1000;
const COLUMNS: usize = 250;
/// The most columns of a sheet.
const WIDEST: usize = 16_384;

/// The text of cells, each in its column. In all texts of one sheet the same cell has the same place.
struct Grid {
    text: Flow,
    line: usize,
    column: usize,
}

impl Grid {
    fn new(most: usize) -> Grid {
        Grid {
            text: Flow::new(most),
            line: 0,
            column: 0,
        }
    }

    fn put(&mut self, line: usize, column: usize, text: &str) {
        if text.is_empty() {
            return;
        }
        while self.line < line && !self.text.is_cut() {
            self.text.add("\n");
            self.line += 1;
            self.column = 0;
        }
        while self.column < column && !self.text.is_cut() {
            self.text.add("\t");
            self.column += 1;
        }
        // A cell of several lines would be several rows.
        let is_blank = |letter: char| matches!(letter, '\n' | '\r' | '\t');
        if text.contains(is_blank) {
            let text = text.replace("\r\n", "\n").replace(is_blank, " ");
            self.text.add(&text);
        } else {
            self.text.add(text);
        }
    }
}

/// Takes the cells of a sheet.
struct Cells<'a> {
    shared: &'a Shared,
    cancel: &'a CancelToken,
    /// Nobody sees any of it.
    is_hidden: bool,
    seen: Grid,
    hidden: Grid,
    kept: Grid,
    /// Whether a column is one that is not shown, by its number.
    columns: Vec<bool>,
    /// The row before, and its line.
    row: usize,
    line: usize,
    /// What is printed at the top and the foot of the pages, and whether that is being read.
    heads: String,
    is_head: bool,
    /// The text of one of them is not in the file.
    is_partial: bool,
}

impl Watch for Cells<'_> {
    const NEEDS_VALUES: bool = false;

    fn row(&mut self, row: Row<'_>) -> Result<ControlFlow<()>, NotMade> {
        if row.cells.is_empty() {
            return Ok(ControlFlow::Continue(()));
        }
        // Lines are counted from zero.
        self.line +=
            row.number.saturating_sub(self.row).clamp(1, ROWS) - usize::from(self.row == 0);
        self.row = row.number;
        let (mut before, mut column) = (1, 0);
        for cell in row.cells {
            column += cell.column.saturating_sub(before).min(COLUMNS);
            before = cell.column;
            let shown = self.shared.shown(cell);
            self.is_partial |= self.shared.is_lost(cell);
            let concealed = self.shared.concealed(cell, &shown);
            let is_hidden = self.is_hidden
                || row.is_hidden
                || concealed.is_some()
                || self.columns.get(cell.column).is_some_and(|hides| *hides);
            let shown = concealed.unwrap_or(shown);
            let grid = if is_hidden {
                &mut self.hidden
            } else {
                &mut self.seen
            };
            grid.put(self.line, column, &shown);
            if let Some(kept) = self.shared.kept(cell, &shown) {
                self.kept.put(self.line, column, &kept);
            }
        }
        // One row may have as many cells as another sheet.
        going(self.cancel)?;
        Ok(if self.seen.text.is_cut() {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        })
    }

    fn beside(&mut self, event: &Event<'_>) {
        match event {
            Event::Start(tag) | Event::Empty(tag) => match tag.local_name().as_ref() {
                b"col" if is_out_of_sight(tag, "width") => {
                    let end = |name| said(tag, name).and_then(|end| end.trim().parse().ok());
                    let last = end("max").unwrap_or(0).min(WIDEST);
                    let first = end("min").unwrap_or(0).min(last);
                    self.columns.resize(self.columns.len().max(last + 1), false);
                    self.columns[first..=last].fill(true);
                }
                name => {
                    self.is_head = matches!(event, Event::Start(_))
                        && (name.ends_with(b"Header") || name.ends_with(b"Footer"));
                }
            },
            Event::End(_) => {
                if std::mem::take(&mut self.is_head) {
                    self.heads.push('\n');
                }
            }
            event if self.is_head => add(&mut self.heads, event),
            _ => {}
        }
    }
}

/// Keeps what is written in the workbook in `bytes`.
pub(super) fn workbook(
    bytes: &[u8],
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    let mut parts = Parts::of(bytes)?;
    let (Sheets { sheets, has_others }, shared) = book(&mut parts, MACROS, cancel)?;
    if has_others {
        gathered.is_cut();
    }
    let mut read = 0;
    let mut after = Vec::new();
    for sheet in &sheets {
        going(cancel)?;
        if gathered.is_full() {
            gathered.is_cut();
            break;
        }
        match cells(&mut parts, sheet, &shared, gathered, cancel) {
            Ok(heads) => {
                read += 1;
                after.push(heads);
            }
            Err(why @ (NotMade::Cancelled | NotMade::TooLarge | NotMade::TooMuch)) => {
                return Err(why);
            }
            // It may be damaged, where the others are not.
            Err(_) => gathered.is_cut(),
        }
    }
    if read == 0 && !sheets.is_empty() {
        return Err(NotMade::Broken);
    }
    for heads in after {
        gathered.put(Place::HeadFoot, false, &heads);
    }
    for sheet in &sheets {
        let links = margins::links(&mut parts, &sheet.part, gathered);
        for part in of_kind(&links, &["comments", "threadedComment"]) {
            let read = margins::comment(&mut parts, part, gathered, cancel);
            margins::beside(read, gathered)?;
        }
    }
    let main = parts.main();
    let links = margins::links(&mut parts, &main, gathered);
    margins::of_pivots(&mut parts, &links, gathered, cancel)?;
    margins::of_file(&mut parts, gathered, cancel)
}

/// Keeps what is in the cells of `sheet`, and what is drawn over them. Gives what is printed at the top and
/// the foot of its pages.
fn cells(
    parts: &mut Parts<'_>,
    sheet: &Sheet,
    shared: &Shared,
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<String, NotMade> {
    let most = gathered.left();
    let mut cells = Cells {
        shared,
        cancel,
        is_hidden: !sheet.is_shown,
        seen: Grid::new(most),
        hidden: Grid::new(most),
        kept: Grid::new(most),
        columns: Vec::new(),
        row: 0,
        line: 0,
        heads: String::new(),
        is_head: false,
        is_partial: false,
    };
    let read = read_sheet(cancel, parts.reader(&sheet.part)?, &mut cells);
    if cells.is_partial {
        gathered.is_cut();
    }
    let place = Place::Sheet(sheet.name.clone());
    gathered.put_flow(place.clone(), false, cells.seen.text);
    gathered.put_flow(place.clone(), true, cells.hidden.text);
    let drawings = margins::links(parts, &sheet.part, gathered);
    for part in of_kind(&drawings, &["drawing"]) {
        let mut words = Drawn::new(gathered.left());
        let read = parts
            .reader(part)
            .and_then(|mut reader| drawn(&mut reader, Leaves::Nothing, &mut words, cancel));
        words.put(&place, !sheet.is_shown, gathered);
        margins::beside(read, gathered)?;
        let links = margins::links(parts, part, gathered);
        for part in of_kind(&links, &["diagramData"]) {
            let read = diagram(parts, part, gathered, &place, !sheet.is_shown, cancel);
            margins::beside(read, gathered)?;
        }
    }
    gathered.put_flow(Place::Values(sheet.name.clone()), true, cells.kept.text);
    read?;
    Ok(margins::head(&cells.heads))
}
