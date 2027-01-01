//! What the sheets of a workbook show.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::ops::ControlFlow;

use quick_xml::events::{BytesStart, Event};
use rf_vfs::CancelToken;

use super::format::Format;
use super::sheet::is_code;
use super::text::one_end;
use super::{COLUMNS, LARGEST, MARK, OFTEN, check, put, put_row};
use crate::parts::{HELD, Link, Parts, Reader, add, each, said, said_as};
use crate::whole::{self, going};
use crate::work::{Work, share};
use crate::{Made, NotMade};

/// The most sheets, and the most places of all of them, up to the last row and the last column of each
/// that hold something: a file of commas helps nobody.
const SHEETS: usize = 5_000;
const PLACES: usize = 100_000_000;
/// The most bytes of what is shown: many cells may share one long text.
const SHOWN: usize = if cfg!(test) { 32 << 20 } else { 2 << 30 };
/// How a file of the kind before begins, and one that is locked.
const OLD: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
const LOCKED: &str = "EncryptedPackage";

/// What the link to a sheet with cells says that it is, and what those to one of old macros do: programs
/// run what its cells say.
pub(crate) const CELLS: &[&str] = &["worksheet"];
pub(crate) const MACROS: &[&str] = &["worksheet", "xlMacrosheet", "xlIntlMacrosheet"];

/// A sheet with cells.
pub(crate) struct Sheet {
    pub name: String,
    pub is_shown: bool,
    /// The part it is in.
    pub part: String,
}

/// The sheets of a workbook.
pub(crate) struct Sheets {
    pub sheets: Vec<Sheet>,
    /// There is one of another kind that may have words on it, which one of a chart alone has not.
    pub has_others: bool,
}

/// What the cells of all sheets take from elsewhere.
#[derive(Default)]
pub(crate) struct Shared {
    texts: Texts,
    formats: Vec<Format>,
    /// Whether days are counted from 1904.
    later: bool,
}

/// Many texts in one.
#[derive(Default)]
struct Texts {
    all: String,
    ends: Vec<usize>,
}

/// A file for each sheet that is shown and holds something.
pub(super) fn made(work: &mut Work<'_>) -> Result<Vec<Made>, NotMade> {
    let bytes = whole::bytes(work, 0, LARGEST)?;
    if bytes.starts_with(OLD) {
        let locked: Vec<u8> = LOCKED.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let is_locked = bytes.windows(locked.len()).any(|part| part == locked);
        return Err(if is_locked {
            NotMade::Locked
        } else {
            NotMade::Broken
        });
    }
    let mut parts = Parts::of(&bytes)?;
    let (Sheets { sheets, .. }, shared) = book(&mut parts, CELLS, work.cancel)?;
    let (sheets, hidden): (Vec<Sheet>, Vec<Sheet>) =
        sheets.into_iter().partition(|sheet| sheet.is_shown);
    if sheets.is_empty() {
        return Err(NotMade::Broken);
    }

    // Which of them hold something is known before the files get their names.
    let mut full = Vec::new();
    let count = sheets.len();
    let left = parts.left;
    let mut places = 0_usize;
    for (index, sheet) in sheets.into_iter().enumerate() {
        let size = extent(work.cancel, parts.reader(&sheet.part)?)?;
        places = places.saturating_add(size.0.saturating_mul(size.1));
        if places > PLACES {
            return Err(NotMade::TooMuch);
        }
        if size.0 > 0 {
            full.push((sheet, size));
        }
        (work.tell)(0.4 * share(index + 1, count));
    }
    // They are read once more, which is not more of them.
    parts.left = left;
    if full.is_empty() {
        return Err(NotMade::Nothing);
    }
    let names = names(work, &full);
    let mut files = whole::Files::default();
    let mut made = Vec::new();
    let mut shown = 0;
    let count = full.len();
    for (index, ((sheet, size), name)) in full.into_iter().zip(names).enumerate() {
        let path = work.place(&name);
        let reader = parts.reader(&sheet.part)?;
        files.file(work, path.clone(), |work, file| {
            put(file, MARK)?;
            let mut row = Vec::new();
            let mut next = 1;
            let empty = vec![Cow::Borrowed(""); size.1];
            read_rows(work.cancel, reader, |number, cells| {
                if number > size.0 {
                    return Ok(());
                }
                while next < number {
                    put_row(file, &empty)?;
                    next += 1;
                }
                next += 1;
                row.clear();
                row.resize(size.1, Cow::Borrowed(""));
                for cell in cells.iter().filter(|cell| cell.column <= size.1) {
                    let text = shared.shown(cell);
                    shown += text.len();
                    if shown > SHOWN {
                        return Err(NotMade::TooMuch);
                    }
                    row[cell.column - 1] = text.into();
                }
                put_row(file, &row)
            })
        })?;
        made.push(Made::new(path, name));
        (work.tell)(0.4 + 0.6 * share(index + 1, count));
    }
    let is_partial = any_holds(&mut parts, &hidden, work.cancel)?;
    for made in &mut made {
        made.is_partial = is_partial;
    }
    files.keep();
    Ok(made)
}

/// Whether some of the workbook in `bytes` is hidden. When what is shown was never worked out it is
/// [`NotMade::NoValues`].
pub(crate) fn hides_some(bytes: &[u8], cancel: &CancelToken) -> Result<bool, NotMade> {
    let mut parts = Parts::of(bytes)?;
    let sheets = listed(&mut parts, CELLS)?.sheets.sheets;
    let (sheets, hidden): (Vec<Sheet>, Vec<Sheet>) =
        sheets.into_iter().partition(|sheet| sheet.is_shown);
    for sheet in &sheets {
        extent(cancel, parts.reader(&sheet.part)?)?;
    }
    any_holds(&mut parts, &hidden, cancel)
}

/// Whether one of `sheets` holds something. One that cannot be read does.
fn any_holds(
    parts: &mut Parts<'_>,
    sheets: &[Sheet],
    cancel: &CancelToken,
) -> Result<bool, NotMade> {
    for sheet in sheets {
        let reader = parts.reader(&sheet.part);
        let is_empty = reader.and_then(|reader| Ok(extent(cancel, reader)?.0 == 0));
        going(cancel)?;
        if is_empty != Ok(true) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What the files of `sheets` are called: as the workbook when it is only one, and else as it and the
/// sheet.
fn names<T>(work: &Work<'_>, sheets: &[(Sheet, T)]) -> Vec<OsString> {
    if sheets.len() == 1 {
        return vec![work.named(".csv")];
    }
    let mut known = HashSet::new();
    let name = |(sheet, _): &(Sheet, T)| {
        let sign = |letter: char| {
            matches!(letter, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                || letter.is_control()
        };
        let name = sheet.name.replace(sign, "_");
        let mut free = name.clone();
        let mut number = 2;
        // Some systems take small and large letters for the same.
        while !known.insert(free.to_lowercase()) {
            free = format!("{name} ({number})");
            number += 1;
        }
        work.named(&format!("_{free}.csv"))
    };
    sheets.iter().map(name).collect()
}

/// The sheets of the workbook of `parts` that are one of `kinds`, and what their cells take from elsewhere.
pub(crate) fn book(
    parts: &mut Parts<'_>,
    kinds: &[&str],
    cancel: &CancelToken,
) -> Result<(Sheets, Shared), NotMade> {
    let List {
        sheets,
        links,
        later,
    } = listed(parts, kinds)?;
    let mut shared = Shared {
        later,
        ..Shared::default()
    };
    for link in links.values() {
        going(cancel)?;
        match &*link.kind {
            "sharedStrings" => {
                if let Some(reader) = parts.reader_up_to(&link.part, HELD)? {
                    shared.texts = texts(cancel, reader)?;
                }
            }
            "styles" => {
                if let Some(reader) = parts.reader_up_to(&link.part, HELD)? {
                    shared.formats = formats(reader)?;
                }
            }
            _ => {}
        }
    }
    Ok((sheets, shared))
}

/// What a workbook says of itself.
struct List {
    sheets: Sheets,
    links: HashMap<String, Link>,
    /// See [`Shared::later`].
    later: bool,
}

fn listed(parts: &mut Parts<'_>, kinds: &[&str]) -> Result<List, NotMade> {
    let links = parts.links("")?;
    let book = links
        .into_values()
        .find(|link| link.kind == "officeDocument");
    let book = book.map_or_else(|| "xl/workbook.xml".to_owned(), |link| link.part);
    let links = parts.links(&book)?;
    let mut later = false;
    let mut sheets = Vec::new();
    let mut has_others = false;
    each(&mut parts.reader(&book)?, |tag| {
        match tag.local_name().as_ref() {
            b"workbookPr" => {
                later = said(tag, "date1904").is_some_and(|it| it == "1" || it == "true");
            }
            b"sheet" => {
                let id = said(tag, "r:id").or_else(|| said_as(tag, "id"));
                let link = id.and_then(|id| links.get(&id));
                has_others |= link
                    .is_none_or(|link| link.kind != "chartsheet" && !kinds.contains(&&*link.kind));
                if let Some(link) = link.filter(|link| kinds.contains(&&*link.kind)) {
                    sheets.push(Sheet {
                        name: said(tag, "name").unwrap_or_default(),
                        is_shown: said(tag, "state").is_none_or(|state| state == "visible"),
                        part: link.part.clone(),
                    });
                }
            }
            _ => {}
        }
        if sheets.len() > SHEETS {
            return Err(NotMade::TooLarge);
        }
        Ok(())
    })?;
    Ok(List {
        sheets: Sheets { sheets, has_others },
        links,
        later,
    })
}

/// `text` with the letters that a workbook writes in its own way: `_x000D_`.
fn unescaped(text: &str) -> Cow<'_, str> {
    if !text.contains("_x") {
        return text.into();
    }
    let mut all = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("_x") {
        let (before, code) = rest.split_at(at);
        all.push_str(before);
        let letter = is_code(code.as_bytes())
            .then(|| u32::from_str_radix(&code[2..6], 16).ok())
            .flatten()
            .and_then(char::from_u32);
        if let Some(letter) = letter {
            all.push(letter);
            rest = &code[7..];
        } else {
            all.push_str("_x");
            rest = &code[2..];
        }
    }
    all.push_str(rest);
    all.into()
}

/// The texts that cells share.
fn texts(cancel: &CancelToken, mut reader: Reader<'_>) -> Result<Texts, NotMade> {
    let mut texts = Texts::default();
    let mut held = Vec::new();
    let mut text = String::new();
    // Whether this is a part of a text, and not how it is spoken.
    let (mut is_text, mut spoken) = (false, false);
    loop {
        let event = reader.next(&mut held)?;
        match &event {
            Event::Start(tag) => match tag.local_name().as_ref() {
                b"t" => is_text = !spoken,
                b"rPh" => spoken = true,
                _ => {}
            },
            Event::End(tag) => match tag.local_name().as_ref() {
                b"t" => is_text = false,
                b"rPh" => spoken = false,
                b"si" => {
                    texts.all.push_str(&unescaped(&text));
                    texts.ends.push(texts.all.len());
                    text.clear();
                    if texts.ends.len() % OFTEN == 0 {
                        going(cancel)?;
                    }
                }
                _ => {}
            },
            Event::Empty(tag) if tag.local_name().as_ref() == b"si" => {
                texts.ends.push(texts.all.len());
            }
            Event::Eof => return Ok(texts),
            event if is_text => add(&mut text, event),
            _ => {}
        }
    }
}

/// The formats of cells, by the numbers that these have for them.
fn formats(mut reader: Reader<'_>) -> Result<Vec<Format>, NotMade> {
    let mut own: HashMap<u32, String> = HashMap::new();
    let mut ids = Vec::new();
    let mut held = Vec::new();
    // There is another list of the same kind, of those that have names.
    let mut is_of_cells = false;
    loop {
        match reader.next(&mut held)? {
            Event::Start(tag) | Event::Empty(tag) => match tag.local_name().as_ref() {
                b"cellXfs" => is_of_cells = true,
                b"cellStyleXfs" | b"cellStyles" | b"dxfs" => is_of_cells = false,
                b"numFmt" => {
                    let id = said(&tag, "numFmtId").and_then(|id| id.parse().ok());
                    if let (Some(id), Some(code)) = (id, said(&tag, "formatCode")) {
                        own.insert(id, code);
                    }
                }
                b"xf" if is_of_cells && ids.len() < COLUMNS * 4 => {
                    let id = said(&tag, "numFmtId").and_then(|id| id.parse().ok());
                    ids.push(id.unwrap_or(0));
                }
                _ => {}
            },
            Event::End(tag) if tag.local_name().as_ref() == b"cellXfs" => is_of_cells = false,
            Event::Eof => break,
            _ => {}
        }
    }
    let format = |id: &u32| {
        own.get(id)
            .map_or_else(|| Format::known(*id), |code| Format::of(code))
    };
    Ok(ids.iter().map(format).collect())
}

/// A cell that holds something.
pub(crate) struct Cell {
    /// Counted from 1, as in a file.
    pub column: usize,
    /// What it says that its value is.
    kind: Value,
    format: usize,
    text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Value {
    Number,
    /// The place of a text that is shared.
    Shared,
    Truth,
    Text,
}

/// The last row and the last column of a sheet that hold something; zeros for none.
fn extent(cancel: &CancelToken, reader: Reader<'_>) -> Result<(usize, usize), NotMade> {
    let (mut rows, mut columns) = (0, 0);
    read_rows(cancel, reader, |number, cells| {
        for cell in cells {
            rows = number;
            columns = columns.max(cell.column);
        }
        Ok(())
    })?;
    Ok((rows, columns))
}

/// A row that is written in a sheet.
pub(crate) struct Row<'a> {
    /// Counted from 1, as in a file.
    pub number: usize,
    /// It is hidden, or has no height.
    pub is_hidden: bool,
    pub cells: &'a [Cell],
}

/// Who reads a sheet.
pub(crate) trait Watch {
    /// A formula that no program has worked out yet is [`NotMade::NoValues`]; or else what is written in
    /// its cell is the formula.
    const NEEDS_VALUES: bool;

    /// Takes the next row. Nothing more is read when it breaks.
    fn row(&mut self, row: Row<'_>) -> Result<ControlFlow<()>, NotMade>;

    /// Takes what is written in the sheet beside its rows.
    fn beside(&mut self, _event: &Event<'_>) {}
}

/// Takes the values of all rows.
struct Values<F>(F);

impl<F: FnMut(usize, &[Cell]) -> Result<(), NotMade>> Watch for Values<F> {
    const NEEDS_VALUES: bool = true;

    fn row(&mut self, row: Row<'_>) -> Result<ControlFlow<()>, NotMade> {
        (self.0)(row.number, row.cells)?;
        Ok(ControlFlow::Continue(()))
    }
}

/// Hands each row that is written in a sheet to `see`, with its number and its cells.
fn read_rows(
    cancel: &CancelToken,
    reader: Reader<'_>,
    see: impl FnMut(usize, &[Cell]) -> Result<(), NotMade>,
) -> Result<(), NotMade> {
    read_sheet(cancel, reader, &mut Values(see))
}

/// Hands all that is written in a sheet to `watch`.
pub(crate) fn read_sheet<W: Watch>(
    cancel: &CancelToken,
    mut reader: Reader<'_>,
    watch: &mut W,
) -> Result<(), NotMade> {
    let (mut held, mut held_too) = (Vec::new(), Vec::new());
    let mut cells: Vec<Cell> = Vec::new();
    let mut row = 0;
    let mut is_hidden = false;
    let mut column = 0;
    let mut count = 0;
    loop {
        match reader.next(&mut held)? {
            Event::Start(tag) if tag.local_name().as_ref() == b"row" => {
                row = begun(&tag, row)?;
                is_hidden = is_out_of_sight(&tag, "ht");
                column = 0;
                cells.clear();
            }
            Event::Empty(tag) if tag.local_name().as_ref() == b"row" => row = begun(&tag, row)?,
            Event::Start(tag) if tag.local_name().as_ref() == b"c" => {
                let mut cell = cell_of(&tag, column)?;
                column = cell.column;
                read_cell(&mut reader, &mut held_too, &mut cell, W::NEEDS_VALUES)?;
                if !cell.text.is_empty() {
                    cells.push(cell);
                }
            }
            Event::Empty(tag) if tag.local_name().as_ref() == b"c" => {
                column = cell_of(&tag, column)?.column;
            }
            Event::End(tag) if tag.local_name().as_ref() == b"row" => {
                let read = Row {
                    number: row,
                    is_hidden,
                    cells: &cells,
                };
                if watch.row(read)?.is_break() {
                    return Ok(());
                }
                count += 1;
                if count % OFTEN == 0 {
                    going(cancel)?;
                }
            }
            Event::Eof => return Ok(()),
            event => watch.beside(&event),
        }
    }
}

/// Whether the row or the columns of `tag` are not shown. One that somebody filtered out, or that is in a
/// group that is closed, says the same as one that was hidden; `size` is what says how large it is.
pub(crate) fn is_out_of_sight(tag: &BytesStart<'_>, size: &str) -> bool {
    let is_hidden = said(tag, "hidden").is_some_and(|it| it == "1" || it == "true");
    let size = said(tag, size).and_then(|size| size.trim().parse::<f64>().ok());
    is_hidden || size.is_some_and(|size| size <= 0.0)
}

/// The number of the row that `tag` begins, after the row `last`. They come in their order.
fn begun(tag: &BytesStart<'_>, last: usize) -> Result<usize, NotMade> {
    let number = match said(tag, "r") {
        Some(number) => number.trim().parse().map_err(|_| NotMade::Broken)?,
        None => last + 1,
    };
    check(number, 0)?;
    if number <= last {
        return Err(NotMade::Broken);
    }
    Ok(number)
}

/// The cell that `tag` begins, after the one in the column `last`.
fn cell_of(tag: &BytesStart<'_>, last: usize) -> Result<Cell, NotMade> {
    let column = match said(tag, "r") {
        Some(name) => {
            let letters = name.bytes().take_while(u8::is_ascii_alphabetic);
            let column = letters.fold(0_usize, |column, letter| {
                let letter = usize::from(letter.to_ascii_uppercase() - b'A') + 1;
                column.saturating_mul(26).saturating_add(letter)
            });
            if column == 0 { last + 1 } else { column }
        }
        None => last + 1,
    };
    check(0, column)?;
    let kind = match said(tag, "t").as_deref() {
        None | Some("n") => Value::Number,
        Some("s") => Value::Shared,
        Some("b") => Value::Truth,
        Some(_) => Value::Text,
    };
    let format = said(tag, "s").and_then(|format| format.parse().ok());
    Ok(Cell {
        column,
        kind,
        format: format.unwrap_or(0),
        text: String::new(),
    })
}

/// Reads the text of `cell`, up to its end. A formula has its value beside it, once a program worked it
/// out: without that nobody here knows what it shows ([`Watch::NEEDS_VALUES`]). Some programs that do not
/// work it out leave the place of the value empty, which only that of a text is otherwise.
fn read_cell(
    reader: &mut Reader<'_>,
    held: &mut Vec<u8>,
    cell: &mut Cell,
    needs_values: bool,
) -> Result<(), NotMade> {
    let (mut is_text, mut spoken) = (false, false);
    let (mut is_formula, mut has_value) = (false, false);
    let (mut formula, mut in_formula) = (String::new(), false);
    loop {
        let event = reader.next(held)?;
        if let Event::Start(tag) | Event::Empty(tag) = &event {
            let name = tag.local_name();
            is_formula |= name.as_ref() == b"f";
            has_value |= matches!(name.as_ref(), b"v" | b"is");
        }
        match &event {
            Event::Start(tag) => match tag.local_name().as_ref() {
                b"v" | b"t" => is_text = !spoken,
                b"rPh" => spoken = true,
                b"f" => in_formula = !needs_values,
                _ => {}
            },
            Event::End(tag) => match tag.local_name().as_ref() {
                b"v" | b"t" => is_text = false,
                b"rPh" => spoken = false,
                b"f" => in_formula = false,
                b"c" => {
                    let is_empty = cell.text.trim().is_empty();
                    let is_known = has_value && !(is_empty && matches!(cell.kind, Value::Number));
                    if is_known || !is_formula {
                        return Ok(());
                    }
                    if needs_values {
                        return Err(NotMade::NoValues);
                    }
                    cell.kind = Value::Text;
                    cell.text = format!("={formula}");
                    return Ok(());
                }
                _ => {}
            },
            Event::Eof => return Err(NotMade::Broken),
            event if is_text => add(&mut cell.text, event),
            event if in_formula => add(&mut formula, event),
            _ => {}
        }
    }
}

impl Shared {
    /// What `cell` holds, when its format has it show nothing. `shown` is what it would show. Many leave
    /// out what is zero, which hides nothing.
    pub fn concealed(&self, cell: &Cell, shown: &str) -> Option<String> {
        let format = self.formats.get(cell.format)?;
        let number = cell.text.trim();
        let is_zero = number.parse().is_ok_and(|it: f64| it == 0.0);
        let held = match cell.kind {
            Value::Number if shown.trim().is_empty() && !is_zero => number,
            Value::Shared | Value::Text if format.hides_texts => shown,
            _ => return None,
        };
        (!held.trim().is_empty()).then(|| held.to_owned())
    }

    /// What `cell` holds, when that is not what it shows; `None` for the same, and for a day, which is
    /// only a number in the file.
    pub fn kept(&self, cell: &Cell, shown: &str) -> Option<String> {
        if cell.kind != Value::Number {
            return None;
        }
        let number = cell.text.trim().parse::<f64>().ok()?;
        let format = self.formats.get(cell.format)?;
        if !number.is_finite() || format.is_of_time(number) {
            return None;
        }
        // A number as a workbook shows it when nobody asks for more.
        let kept = Format::default().shown(number, self.later);
        (kept != shown).then_some(kept)
    }

    /// Whether the text that `cell` shows is not in the file, as in one that is damaged.
    pub fn is_lost(&self, cell: &Cell) -> bool {
        cell.kind == Value::Shared && !cell.text.trim().is_empty() && self.texts.of(cell).is_none()
    }

    /// What `cell` shows.
    pub fn shown(&self, cell: &Cell) -> String {
        let text = cell.text.as_str();
        match cell.kind {
            Value::Number => {
                let number = text.trim().parse::<f64>().ok();
                let Some(number) = number.filter(|number| number.is_finite()) else {
                    return text.to_owned();
                };
                match self.formats.get(cell.format) {
                    Some(format) => format.shown(number, self.later),
                    None => Format::default().shown(number, self.later),
                }
            }
            Value::Shared => one_end(self.texts.of(cell).unwrap_or_default()),
            Value::Truth => match text.trim() {
                "0" | "false" => "FALSE".to_owned(),
                _ => "TRUE".to_owned(),
            },
            Value::Text => one_end(&unescaped(text)),
        }
    }
}

impl Texts {
    /// The one that `cell` shows; `None` when there is none.
    fn of(&self, cell: &Cell) -> Option<&str> {
        let index: usize = cell.text.trim().parse().ok()?;
        let end = self.ends.get(index)?;
        let begin = index.checked_sub(1).map_or(0, |before| self.ends[before]);
        Some(&self.all[begin..*end])
    }
}
