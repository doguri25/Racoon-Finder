//! Workbooks with one sheet.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::io::{self, BufWriter, Write};
use std::ops::RangeInclusive;

use zip::ZipWriter;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;

use super::text::Rows;
use super::{OFTEN, check, put};
use crate::work::Work;
use crate::{Made, NotMade, whole};

/// The most UTF-16 units of a cell, and of the name of a sheet.
const CELL: usize = 32_767;
const NAME: usize = 31;
/// The most cells that are written: a workbook of more opens in no program.
const CELLS: usize = 30_000_000;
/// How wide columns are, in digits.
const WIDTH: RangeInclusive<usize> = 8..=60;
/// The most digits of a whole number that are shown as they are, and the most that a number keeps.
const SHOWN: usize = 11;
const KEPT: usize = 15;

// The looks of cells, by their place in the list of them.
const PLAIN: usize = 0;
/// A text that a program would make a number or a date of once somebody types in its cell.
const TEXT: usize = 1;
const LINES: usize = 2;
const TEXT_LINES: usize = 3;
/// The first of those for numbers with so many digits after the point, without and with commas.
const NUMBERS: usize = 4;
const GROUPED: usize = NUMBERS + KEPT + 1;

const TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#;
const LINKS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
const BOOK_LINKS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#;
const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const BY_ID: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// What a cell becomes.
#[derive(Debug, PartialEq, Eq)]
enum Cell<'a> {
    /// The number as the file has it, and its look.
    Number(Cow<'a, str>, usize),
    Text(usize),
}

/// The workbook of the table that `rows` reads, from its first row each time.
pub(super) fn made<'a>(
    work: &mut Work<'_>,
    rows: impl Fn() -> Rows<'a>,
) -> Result<Vec<Made>, NotMade> {
    // How wide the columns are stands before the rows.
    let widths = widths(work, rows())?;
    let stem = work.named("");
    let name = sheet_name(&stem.to_string_lossy());
    let file = work.named(".xlsx");
    let path = work.place(&file);
    let mut files = whole::Files::default();
    files.file(work, path.clone(), |work, file| {
        let mut zip = ZipWriter::new(file);
        let book = format!(
            "{HEAD}<workbook xmlns=\"{MAIN}\" xmlns:r=\"{BY_ID}\"><sheets><sheet name=\"{}\" \
             sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>",
            escaped(&name)
        );
        for (name, text) in [
            ("[Content_Types].xml", TYPES),
            ("_rels/.rels", LINKS),
            ("xl/workbook.xml", &*book),
            ("xl/_rels/workbook.xml.rels", BOOK_LINKS),
            ("xl/styles.xml", &*looks()),
        ] {
            begin(&mut zip, name)?;
            put(&mut zip, text)?;
        }
        begin(&mut zip, "xl/worksheets/sheet1.xml")?;
        // The zip takes small pieces one by one.
        let mut sheet = BufWriter::with_capacity(64 * 1024, &mut zip);
        put_sheet(work, &mut sheet, rows(), &widths)?;
        sheet.flush()?;
        drop(sheet);
        zip.finish().map(|_| ()).map_err(unzipped)
    })?;
    files.keep();
    Ok(vec![Made::new(path, file)])
}

fn begin<W: Write + io::Seek>(zip: &mut ZipWriter<W>, name: &str) -> Result<(), NotMade> {
    zip.start_file(name, SimpleFileOptions::default())
        .map_err(unzipped)
}

fn unzipped(error: ZipError) -> NotMade {
    io::Error::from(error).into()
}

/// How wide each column is, once it is seen that all of it fits into a sheet.
fn widths(work: &mut Work<'_>, mut rows: Rows<'_>) -> Result<Vec<usize>, NotMade> {
    let mut widths: Vec<usize> = Vec::new();
    let mut row = Vec::new();
    let (mut count, mut cells) = (0, 0);
    while rows.read(&mut row) {
        count += 1;
        check(count, row.len())?;
        if count % OFTEN == 0 {
            whole::checkpoint(work)?;
            (work.tell)(rows.share() * 0.3);
        }
        if widths.len() < row.len() {
            widths.resize(row.len(), *WIDTH.start());
        }
        for (cell, width) in row.iter().zip(&mut widths) {
            if cell.is_empty() {
                continue;
            }
            cells += 1;
            // A letter has three bytes at most for each of its units.
            if cell.len() > CELL && cell.encode_utf16().count() > CELL {
                return Err(NotMade::TooLarge);
            }
            if *width < *WIDTH.end() {
                let lines = cell.split('\n').map(wide);
                *width = (*width).max(lines.max().unwrap_or(0) + 2);
            }
        }
        if cells > CELLS {
            return Err(NotMade::TooMuch);
        }
    }
    for width in &mut widths {
        *width = (*width).min(*WIDTH.end());
    }
    Ok(widths)
}

/// How wide `line` is, in digits. It stops where the widest column ends.
fn wide(line: &str) -> usize {
    let letters = line.chars().take(*WIDTH.end());
    letters
        .map(|letter| if is_wide(letter) { 2 } else { 1 })
        .sum()
}

/// Whether `letter` takes the room of two digits: those of Korean, Chinese and Japanese do.
fn is_wide(letter: char) -> bool {
    matches!(u32::from(letter),
        0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff
        | 0xfe30..=0xfe6f | 0xff00..=0xff60 | 0xffe0..=0xffe6 | 0x1_f300..=0x1_f64f
        | 0x1_f900..=0x1_f9ff | 0x2_0000..=0x3_fffd)
}

/// What the sheet of the file `stem` is called: not all signs may be in it, and it is short.
fn sheet_name(stem: &str) -> String {
    let mut name = String::new();
    let mut length = 0;
    for letter in stem.trim_matches(['\'', ' ']).chars() {
        let is_sign = matches!(letter, '\\' | '/' | '?' | '*' | '[' | ']' | ':');
        let letter = if is_sign || letter.is_control() {
            '_'
        } else {
            letter
        };
        length += letter.len_utf16();
        if length > NAME {
            break;
        }
        name.push(letter);
    }
    let name = name.trim_end_matches(['\'', ' ']);
    // The second is what programs call a list of their own.
    if name.is_empty() || name.eq_ignore_ascii_case("history") {
        return "Sheet1".to_owned();
    }
    name.to_owned()
}

/// The looks of all cells.
fn looks() -> String {
    let mut formats = String::new();
    let mut looks = String::new();
    let mut look = |id: usize, more: &str| {
        let _ = write!(
            looks,
            "<xf numFmtId=\"{id}\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" \
             applyNumberFormat=\"1\"{more}"
        );
    };
    let lines = " applyAlignment=\"1\"><alignment vertical=\"top\" wrapText=\"1\"/></xf>";
    // 49 is that of texts in every program.
    for (id, more) in [(0, "/>"), (49, "/>"), (0, lines), (49, lines)] {
        look(id, more);
    }
    let mut id = 164;
    for whole in ["0", "#,##0"] {
        for digits in 0..=KEPT {
            let point = if digits == 0 { "" } else { "." };
            let zeros = "0".repeat(digits);
            let _ = write!(
                formats,
                "<numFmt numFmtId=\"{id}\" formatCode=\"{whole}{point}{zeros}\"/>"
            );
            look(id, "/>");
            id += 1;
        }
    }
    format!(
        "{HEAD}<styleSheet xmlns=\"{MAIN}\"><numFmts count=\"{}\">{formats}</numFmts>\
         <fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/><family val=\"2\"/></font>\
         </fonts><fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill>\
         <patternFill patternType=\"gray125\"/></fill></fills><borders count=\"1\"><border><left/>\
         <right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count=\"1\">\
         <xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>\
         <cellXfs count=\"{}\">{looks}</cellXfs><cellStyles count=\"1\"><cellStyle name=\"Normal\" \
         xfId=\"0\" builtinId=\"0\"/></cellStyles></styleSheet>",
        2 * (KEPT + 1),
        GROUPED + KEPT + 1
    )
}

fn put_sheet(
    work: &mut Work<'_>,
    file: &mut impl Write,
    mut rows: Rows<'_>,
    widths: &[usize],
) -> Result<(), NotMade> {
    put(file, HEAD)?;
    put(file, &format!("<worksheet xmlns=\"{MAIN}\"><cols>"))?;
    for (index, width) in widths.iter().enumerate() {
        let at = index + 1;
        let column =
            format!("<col min=\"{at}\" max=\"{at}\" width=\"{width}\" customWidth=\"1\"/>");
        put(file, &column)?;
    }
    put(file, "</cols><sheetData>")?;
    let names: Vec<String> = (0..widths.len()).map(column_name).collect();
    let mut row = Vec::new();
    let mut line = String::new();
    let mut count = 0;
    while rows.read(&mut row) {
        count += 1;
        if count % OFTEN == 0 {
            whole::checkpoint(work)?;
            (work.tell)(0.3 + rows.share() * 0.7);
        }
        line.clear();
        for (cell, name) in row.iter().zip(&names) {
            if !cell.is_empty() {
                put_cell(&mut line, cell, name, count);
            }
        }
        if !line.is_empty() {
            put(file, &format!("<row r=\"{count}\">"))?;
            put(file, &line)?;
            put(file, "</row>")?;
        }
    }
    put(file, "</sheetData></worksheet>")
}

fn put_cell(line: &mut String, cell: &str, column: &str, row: usize) {
    let _ = write!(line, "<c r=\"{column}{row}\"");
    let look = |line: &mut String, look: usize| {
        if look != PLAIN {
            let _ = write!(line, " s=\"{look}\"");
        }
    };
    match cell_of(cell) {
        Cell::Number(number, how) => {
            look(line, how);
            let _ = write!(line, "><v>{number}</v></c>");
        }
        Cell::Text(how) => {
            look(line, how);
            // Without this, what is empty around a text goes.
            let is_edged = cell.trim().len() != cell.len() || cell.contains('\n');
            let space = if is_edged {
                " xml:space=\"preserve\""
            } else {
                ""
            };
            let text = escaped(cell);
            let _ = write!(line, " t=\"inlineStr\"><is><t{space}>{text}</t></is></c>");
        }
    }
}

/// What `text` becomes: a number only when all that is seen of it stays so.
fn cell_of(text: &str) -> Cell<'_> {
    if let Some(number) = number_of(text) {
        return number;
    }
    let is_told = text.trim_start().starts_with(|first: char| {
        first.is_ascii_digit() || matches!(first, '=' | '+' | '-' | '@' | '.' | '(')
    });
    Cell::Text(match (is_told, text.contains('\n')) {
        (false, false) => PLAIN,
        (true, false) => TEXT,
        (false, true) => LINES,
        (true, true) => TEXT_LINES,
    })
}

fn number_of(text: &str) -> Option<Cell<'_>> {
    // The longest has fifteen digits, a comma for each three of them, a point and a sign.
    if text.len() > 24 {
        return None;
    }
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, after) = match digits.split_once('.') {
        Some((whole, after)) => (whole, Some(after)),
        None => (digits, None),
    };
    let after = after.map_or(Some(""), |after| (!after.is_empty()).then_some(after))?;
    let is_grouped = whole.contains(',');
    if is_grouped {
        let mut groups = whole.split(',');
        let first = groups.next()?;
        if !(1..=3).contains(&first.len()) || !groups.all(|group| group.len() == 3) {
            return None;
        }
    }
    let whole: Cow<'_, str> = if is_grouped {
        whole.replace(',', "").into()
    } else {
        whole.into()
    };
    let is_digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    let is_number = !whole.is_empty() && is_digits(&whole) && is_digits(after);
    // One that begins with nothing is a number of something: of a phone, a shop, a card.
    if !is_number || (whole.len() > 1 && whole.starts_with('0')) || whole.len() > SHOWN {
        return None;
    }
    let is_nothing = |digits: &str| digits.bytes().all(|digit| digit == b'0');
    if text.starts_with('-') && is_nothing(&whole) && is_nothing(after) {
        return None;
    }
    if whole.len() + after.len() > KEPT {
        return None;
    }
    let look = if is_grouped {
        GROUPED + after.len()
    } else if after.len() > 4 || after.ends_with('0') {
        // By itself it would be shown shorter.
        NUMBERS + after.len()
    } else {
        PLAIN
    };
    let number = if is_grouped {
        text.replace(',', "").into()
    } else {
        text.into()
    };
    Some(Cell::Number(number, look))
}

/// The name of the column `index`: A to Z, AA, AB.
fn column_name(index: usize) -> String {
    let mut left = index + 1;
    let mut name = Vec::new();
    while left > 0 {
        left -= 1;
        name.push(b'A' + u8::try_from(left % 26).unwrap_or(0));
        left /= 26;
    }
    name.iter()
        .rev()
        .map(|letter| char::from(*letter))
        .collect()
}

/// `text` as it stands in the XML of a workbook, which has a way of its own for signs that XML takes
/// none of.
fn escaped(text: &str) -> Cow<'_, str> {
    let is_special = |letter: char| {
        matches!(
            letter,
            '&' | '<' | '>' | '"' | '_' | '\u{fffe}' | '\u{ffff}'
        ) || (letter.is_ascii_control() && !matches!(letter, '\n' | '\t'))
    };
    if !text.contains(is_special) {
        return text.into();
    }
    let mut all = String::with_capacity(text.len() + 16);
    for (at, letter) in text.char_indices() {
        match letter {
            '&' => all.push_str("&amp;"),
            '<' => all.push_str("&lt;"),
            '>' => all.push_str("&gt;"),
            '"' => all.push_str("&quot;"),
            // What looks like that way, but is none.
            '_' if is_code(&text.as_bytes()[at..]) => all.push_str("_x005F_"),
            letter if letter != '_' && is_special(letter) => {
                let _ = write!(all, "_x{:04X}_", u32::from(letter));
            }
            letter => all.push(letter),
        }
    }
    all.into()
}

/// Whether `text` begins with a letter as a workbook writes it: `_x000D_`.
pub(super) fn is_code(text: &[u8]) -> bool {
    matches!(text, [b'_', b'x', a, b, c, d, b'_', ..]
        if [a, b, c, d].iter().all(|digit| digit.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_have_their_names() {
        let names = [0, 25, 26, 701, 702, 16_383].map(column_name);
        assert_eq!(names, ["A", "Z", "AA", "ZZ", "AAA", "XFD"]);
    }

    #[test]
    fn only_what_stays_the_same_is_a_number() {
        let number = |text: &'static str, look| Cell::Number(text.into(), look);
        assert_eq!(cell_of("12"), number("12", PLAIN));
        assert_eq!(cell_of("-12.5"), number("-12.5", PLAIN));
        assert_eq!(cell_of("12.50"), number("12.50", NUMBERS + 2));
        assert_eq!(cell_of("0.00001"), number("0.00001", NUMBERS + 5));
        assert_eq!(cell_of("-1,234.5"), number("-1234.5", GROUPED + 1));
        for text in ["012", "=1", "-", "-0.0", "1,23", "1234,567", "1.", "(5)"] {
            assert_eq!(cell_of(text), Cell::Text(TEXT), "{text}");
        }
        assert_eq!(cell_of("a\nb"), Cell::Text(LINES));
        assert_eq!(cell_of("₩5"), Cell::Text(PLAIN));
        assert_eq!(cell_of(",123"), Cell::Text(PLAIN));
    }
}
