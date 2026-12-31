//! What the sheets of a workbook show.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;

use quick_xml::events::{BytesRef, BytesStart, Event};
use rf_vfs::CancelToken;

use super::format::Format;
use super::sheet::is_code;
use super::text::one_end;
use super::{COLUMNS, LARGEST, MARK, OFTEN, check, put, put_row};
use crate::parts::{HELD, Link, Parts, Reader, each, said, said_as};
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

/// A sheet with cells.
struct Sheet {
    name: String,
    is_shown: bool,
    /// The part it is in.
    part: String,
}

/// What the cells of all sheets take from elsewhere.
#[derive(Default)]
struct Shared {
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
    let (sheets, shared) = book(&mut parts, work.cancel)?;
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
    let sheets = listed(&mut parts)?.sheets;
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

/// The sheets of the workbook of `parts`, and what their cells take from elsewhere.
fn book(parts: &mut Parts<'_>, cancel: &CancelToken) -> Result<(Vec<Sheet>, Shared), NotMade> {
    let List {
        sheets,
        links,
        later,
    } = listed(parts)?;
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
    sheets: Vec<Sheet>,
    links: HashMap<String, Link>,
    /// See [`Shared::later`].
    later: bool,
}

fn listed(parts: &mut Parts<'_>) -> Result<List, NotMade> {
    let links = parts.links("")?;
    let book = links
        .into_values()
        .find(|link| link.kind == "officeDocument");
    let book = book.map_or_else(|| "xl/workbook.xml".to_owned(), |link| link.part);
    let links = parts.links(&book)?;
    let mut later = false;
    let mut sheets = Vec::new();
    each(&mut parts.reader(&book)?, |tag| {
        match tag.local_name().as_ref() {
            b"workbookPr" => {
                later = said(tag, "date1904").is_some_and(|it| it == "1" || it == "true");
            }
            b"sheet" => {
                let id = said(tag, "r:id").or_else(|| said_as(tag, "id"));
                let link = id.and_then(|id| links.get(&id));
                // One of charts, or of programs of old, has no cells.
                if let Some(link) = link.filter(|link| link.kind == "worksheet") {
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
        sheets,
        links,
        later,
    })
}

/// Adds what `event` says to `text`, when it is a part of one.
fn add(text: &mut String, event: &Event<'_>) {
    match event {
        Event::Text(part) => text.push_str(&part.decode().unwrap_or_default()),
        Event::CData(part) => text.push_str(&part.decode().unwrap_or_default()),
        Event::GeneralRef(name) => text.extend(letter(name)),
        _ => {}
    }
}

/// The letter that `&name;` stands for.
fn letter(name: &BytesRef<'_>) -> Option<char> {
    if name.is_char_ref() {
        return name.resolve_char_ref().ok().flatten();
    }
    match &*name.decode().ok()? {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => None,
    }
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
struct Cell {
    /// Counted from 1, as in a file.
    column: usize,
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

/// Hands each row that is written in a sheet to `see`, with its number and its cells.
fn read_rows(
    cancel: &CancelToken,
    mut reader: Reader<'_>,
    mut see: impl FnMut(usize, &[Cell]) -> Result<(), NotMade>,
) -> Result<(), NotMade> {
    let (mut held, mut held_too) = (Vec::new(), Vec::new());
    let mut cells: Vec<Cell> = Vec::new();
    let mut row = 0;
    let mut column = 0;
    let mut count = 0;
    loop {
        match reader.next(&mut held)? {
            Event::Start(tag) if tag.local_name().as_ref() == b"row" => {
                row = begun(&tag, row)?;
                column = 0;
                cells.clear();
            }
            Event::Empty(tag) if tag.local_name().as_ref() == b"row" => row = begun(&tag, row)?,
            Event::Start(tag) if tag.local_name().as_ref() == b"c" => {
                let mut cell = cell_of(&tag, column)?;
                column = cell.column;
                read_cell(&mut reader, &mut held_too, &mut cell)?;
                if !cell.text.is_empty() {
                    cells.push(cell);
                }
            }
            Event::Empty(tag) if tag.local_name().as_ref() == b"c" => {
                column = cell_of(&tag, column)?.column;
            }
            Event::End(tag) if tag.local_name().as_ref() == b"row" => {
                see(row, &cells)?;
                count += 1;
                if count % OFTEN == 0 {
                    going(cancel)?;
                }
            }
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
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
/// out: without that nobody here knows what it shows. Some programs that do not work it out leave the
/// place of the value empty, which only that of a text is otherwise.
fn read_cell(reader: &mut Reader<'_>, held: &mut Vec<u8>, cell: &mut Cell) -> Result<(), NotMade> {
    let (mut is_text, mut spoken) = (false, false);
    let (mut is_formula, mut has_value) = (false, false);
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
                _ => {}
            },
            Event::End(tag) => match tag.local_name().as_ref() {
                b"v" | b"t" => is_text = false,
                b"rPh" => spoken = false,
                b"c" => {
                    let is_empty = cell.text.trim().is_empty();
                    let is_known = has_value && !(is_empty && matches!(cell.kind, Value::Number));
                    return (is_known || !is_formula)
                        .then_some(())
                        .ok_or(NotMade::NoValues);
                }
                _ => {}
            },
            Event::Eof => return Err(NotMade::Broken),
            event if is_text => add(&mut cell.text, event),
            _ => {}
        }
    }
}

impl Shared {
    /// What `cell` shows.
    fn shown(&self, cell: &Cell) -> String {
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
            Value::Shared => {
                let index = text.trim().parse().ok();
                one_end(index.map_or("", |index| self.texts.at(index)))
            }
            Value::Truth => match text.trim() {
                "0" | "false" => "FALSE".to_owned(),
                _ => "TRUE".to_owned(),
            },
            Value::Text => one_end(&unescaped(text)),
        }
    }
}

impl Texts {
    fn at(&self, index: usize) -> &str {
        let Some(end) = self.ends.get(index) else {
            return "";
        };
        let begin = index.checked_sub(1).map_or(0, |before| self.ends[before]);
        &self.all[begin..*end]
    }
}
