//! Tables as text: their encoding, and where their rows and cells begin.

use std::borrow::Cow;

use encoding_rs::{EUC_KR, Encoding, UTF_8, UTF_16BE, UTF_16LE};

use crate::NotMade;

/// How much of a text tells its encoding, and what separates its cells.
const TELLING: usize = 1024 * 1024;
const TELLING_ROWS: usize = 100;
/// How many letters have to be whole for each that is damaged, for an encoding to be the one of a text.
const MOST: usize = 4;
/// The sign that stands for what is no letter.
const LOST: char = '\u{fffd}';
/// What may stand between cells, that which is rarely in one first.
const SEPARATORS: [u8; 4] = *b"\t;|,";
/// How often a quote may be looked for in vain. After that they are letters like all others: a file of
/// nothing but these would be read to its end for each.
const VAIN: usize = 100;

/// The text of `bytes`, without its mark, and whether all of it is there: what is no letter in its
/// encoding is a sign of its own in it.
pub(super) fn decoded(bytes: Vec<u8>) -> Result<(String, bool), NotMade> {
    let encoding = match Encoding::for_bom(&bytes) {
        Some((encoding, _)) => encoding,
        None if bytes.contains(&0) => wide(&bytes).ok_or(NotMade::Broken)?,
        None => match String::from_utf8(bytes) {
            Ok(text) => return Ok((text, true)),
            Err(error) => {
                let bytes = error.into_bytes();
                let encoding = told_by_most(&bytes).ok_or(NotMade::Broken)?;
                let (text, is_damaged) = encoding.decode_without_bom_handling(&bytes);
                return Ok((text.into_owned(), !is_damaged));
            }
        },
    };
    let (text, is_damaged) = encoding.decode_with_bom_removal(&bytes);
    Ok((text.into_owned(), !is_damaged))
}

/// The encoding of `bytes`, which are not UTF-8 throughout, as most of its letters tell it.
///
/// A single one that is damaged rules an encoding out for what guesses them, and leaves one that takes
/// any byte for a letter: all of a long table is rubbish then.
fn told_by_most(bytes: &[u8]) -> Option<&'static Encoding> {
    let (mut whole, mut damaged) = (0, 0);
    for part in bytes.utf8_chunks() {
        whole += part.valid().chars().filter(|it| !it.is_ascii()).count();
        damaged += usize::from(!part.invalid().is_empty());
    }
    // Letters of the older encodings are hardly ever ones of UTF-8 by chance.
    if whole >= damaged * MOST {
        return Some(UTF_8);
    }
    // The first letters that are not of ASCII tell most, and may come late.
    let begin = bytes.iter().position(|byte| !byte.is_ascii());
    let telling = &bytes[begin.unwrap_or(0)..];
    let part = &telling[..telling.len().min(TELLING)];
    let (guess, _) = rf_search::text_encoding(part, part.len() == telling.len())?;
    let (hangul, all) = hangul_in(telling);
    let is_hangul = guess != EUC_KR && hangul * (MOST + 1) >= all * MOST;
    // One with two bytes to a letter would not take all of them either.
    let fails = |encoding: &'static Encoding| {
        let text = encoding.decode_without_bom_handling(bytes).0;
        text.chars().filter(|it| *it == LOST).count()
    };
    if is_hangul && (guess.is_single_byte() || fails(guess) >= fails(EUC_KR)) {
        return Some(EUC_KR);
    }
    Some(guess)
}

/// How many syllables of Hangul are in `bytes` when they are what Korean programs wrote before UTF-8, and
/// how many letters that are not of ASCII there are in all.
fn hangul_in(bytes: &[u8]) -> (usize, usize) {
    let (mut hangul, mut all, mut at) = (0, 0, 0);
    while let Some(&byte) = bytes.get(at) {
        at += 1;
        if byte.is_ascii() {
            continue;
        }
        all += 1;
        if bytes
            .get(at)
            .is_some_and(|next| (0xa1..=0xfe).contains(next))
        {
            at += 1;
            hangul += usize::from((0xb0..=0xc8).contains(&byte));
        }
    }
    (hangul, all)
}

/// Which UTF-16 `bytes` are, which have no mark: one half of each letter of ASCII is nothing.
fn wide(bytes: &[u8]) -> Option<&'static Encoding> {
    let part = &bytes[..bytes.len().min(TELLING)];
    let nothing = |from: usize| part.iter().skip(from).step_by(2).filter(|byte| **byte == 0);
    let (first, second) = (nothing(0).count(), nothing(1).count());
    let enough = part.len() / 8;
    match (first, second) {
        (0, second) if second > enough => Some(UTF_16LE),
        (first, 0) if first > enough => Some(UTF_16BE),
        _ => None,
    }
}

/// The rows of a text.
pub(super) struct Rows<'a> {
    text: &'a str,
    /// Where the next one begins.
    at: usize,
    separator: u8,
    vain: usize,
}

impl<'a> Rows<'a> {
    /// Those of `text`, whose cells are separated by what they tell; by tabs for one that is called so
    /// (`tabs`) when they tell nothing.
    pub fn of(text: &'a str, tabs: bool) -> Rows<'a> {
        let mut rows = Rows {
            text,
            at: 0,
            separator: if tabs { b'\t' } else { b',' },
            vain: 0,
        };
        // How programs that make workbooks are told.
        let first = text.lines().next().unwrap_or_default();
        if let [separator] = first.strip_prefix("sep=").unwrap_or_default().as_bytes()
            && separator.is_ascii_punctuation()
        {
            rows.separator = *separator;
            rows.at = text.find('\n').map_or(text.len(), |end| end + 1);
            return rows;
        }
        if let Some(separator) = told(text, rows.separator) {
            rows.separator = separator;
        }
        rows
    }

    /// The share of the text that was read.
    #[allow(clippy::cast_precision_loss, reason = "it is shown as a share")]
    pub fn share(&self) -> f32 {
        self.at as f32 / self.text.len().max(1) as f32
    }

    /// Reads the next row into `row`; `false` when there is none.
    pub fn read(&mut self, row: &mut Vec<Cow<'a, str>>) -> bool {
        row.clear();
        if self.at >= self.text.len() {
            return false;
        }
        loop {
            row.push(self.cell());
            let end = self.text.as_bytes().get(self.at).copied();
            self.at += 1;
            if end == Some(self.separator) {
                continue;
            }
            // The two signs of Windows are one end.
            if end == Some(b'\r') && self.text.as_bytes().get(self.at) == Some(&b'\n') {
                self.at += 1;
            }
            return true;
        }
    }

    /// The cell that begins here. What ends it is next then.
    fn cell(&mut self) -> Cow<'a, str> {
        let text = self.text;
        let rest = &text[self.at..];
        let quoted = rest.starts_with('"').then(|| self.quoted(rest)).flatten();
        let (inner, length) = quoted.unwrap_or((Cow::Borrowed(""), 0));
        let after = &rest[length..];
        let is_end = |byte: &u8| *byte == self.separator || matches!(byte, b'\r' | b'\n');
        let end = after.bytes().position(|byte| is_end(&byte));
        let after = &after[..end.unwrap_or(after.len())];
        self.at += length + after.len();
        if after.is_empty() {
            return inner;
        }
        // Something between the quote and what separates: it belongs to the cell.
        if inner.is_empty() {
            Cow::Borrowed(after)
        } else {
            Cow::Owned(inner.into_owned() + after)
        }
    }

    /// What the quote at the start of `rest` holds, and how long it is with its quotes. `None` when
    /// nothing ends it.
    fn quoted(&mut self, rest: &'a str) -> Option<(Cow<'a, str>, usize)> {
        if self.vain == VAIN {
            return None;
        }
        let bytes = rest.as_bytes();
        let mut at = 1;
        let mut is_plain = true;
        loop {
            let Some(length) = bytes[at..].iter().position(|byte| *byte == b'"') else {
                self.vain += 1;
                return None;
            };
            at += length;
            if bytes.get(at + 1) != Some(&b'"') {
                break;
            }
            at += 2;
            is_plain = false;
        }
        let inner = &rest[1..at];
        let mut inner = Cow::Borrowed(inner);
        if !is_plain {
            inner = Cow::Owned(inner.replace("\"\"", "\""));
        }
        if inner.contains('\r') {
            inner = Cow::Owned(one_end(&inner));
        }
        Some((inner, at + 1))
    }
}

/// `text` with the one kind of line end that a cell has.
pub(super) fn one_end(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// How a text looks when one of [`SEPARATORS`] separates its cells.
struct Look {
    separator: u8,
    /// How many of its first rows are alike, and how many cells each of those has.
    alike: usize,
    cells: usize,
    /// Whether there are numbers on both sides of it, all the time.
    in_numbers: bool,
}

/// What separates the cells of `text`: that which makes the most of its first rows equally long.
/// `None` when nothing does. `own` is the one that the name of the file says.
fn told(text: &str, own: u8) -> Option<u8> {
    let mut end = text.len().min(TELLING);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let looks = SEPARATORS.map(|separator| looked(&text[..end], separator));
    let most = looks.iter().flatten().map(|look| look.alike).max()?;
    let mut best: Vec<&Look> = looks.iter().flatten().collect();
    best.retain(|look| look.alike == most);
    // `1,5;2,5`: the comma of each number makes the rows alike too.
    let is_point = |look: &Look| look.separator == b',' && look.in_numbers;
    if best.iter().any(|look| !is_point(look)) {
        best.retain(|look| !is_point(look));
    }
    // Hardly anybody writes a tab into a cell. Of others the one that finds more cells is meant.
    let rank = |look: &&Look| {
        let is_own = look.separator == own;
        (look.separator == b'\t', look.cells, is_own)
    };
    // The last of those that are equal is taken, and the first is the rarest.
    let best = best.into_iter().rev().max_by_key(rank);
    best.map(|look| look.separator)
}

/// How `text` looks with `separator`; `None` when that does not separate most of its rows alike.
fn looked(text: &str, separator: u8) -> Option<Look> {
    let mut rows = Rows {
        text,
        at: 0,
        separator,
        vain: 0,
    };
    let mut row = Vec::new();
    let mut lengths: Vec<usize> = Vec::new();
    let mut in_numbers = true;
    while lengths.len() < TELLING_ROWS && rows.read(&mut row) {
        if row.iter().any(|cell| !cell.is_empty()) {
            lengths.push(row.len());
        }
        let is_digit = |letter: Option<char>| letter.is_some_and(|it| it.is_ascii_digit());
        in_numbers &= row
            .windows(2)
            .all(|two| is_digit(two[0].chars().next_back()) && is_digit(two[1].chars().next()));
    }
    let alike = |length: usize| lengths.iter().filter(|other| **other == length).count();
    let several = lengths.iter().filter(|length| **length > 1);
    let (alike, cells) = several.map(|length| (alike(*length), *length)).max()?;
    (alike * 5 >= lengths.len() * 3).then_some(Look {
        separator,
        alike,
        cells,
        in_numbers,
    })
}
