//! What is written in a document, and where: for those who look for something in it, and for those who
//! have it read.
//!
//! - [`text_kind`] tells by the name of a file whether its text can be had, and [`TextReader`] gets it.
//! - Each [`Piece`] says where its words stand. What a program does not show of the file is a piece of
//!   its own, and is told to be hidden; no piece that is shown has any of it.
//! - What is there and was not read is told too ([`DocumentText::not_read`], [`DocumentText::is_cut`],
//!   [`DocumentText::pages_without_text`]): who looks for somebody's number has to know where nobody did.
//!
//! The files are not trusted. All but plain text are read by a program of its own ([`child`]), which gets
//! the bytes and gives the words, both over pipes: nothing of a document is ever written to a disk.

mod child;
mod flow;
mod margins;
mod office;
mod sheet;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fmt;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::Path;

use rf_preview::guarded;
use rf_preview::text::{TextError, TextFile, Way};
use rf_vfs::{CancelToken, ReadStream};
use rhwp::parser::{FileFormat, detect_format};
use serde::{Deserialize, Serialize};

pub use child::TextReader;
pub(crate) use child::{MEMORY, OPTION, serve};
use flow::Flow;

use crate::parts::Parts;
use crate::{NotMade, document, pdf};

/// The most bytes of a file, and the most letters that are kept of one: a book has a million.
const LARGEST: usize = 128 * 1024 * 1024;
const MOST_LETTERS: usize = 4_000_000;
/// How a file begins that holds others the way the older office programs do. 한글 does too, and the newer
/// ones when there is a password.
const OLE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
/// The endings of files that are text as they are.
const PLAIN: [&str; 47] = [
    "txt", "text", "log", "md", "markdown", "csv", "tsv", "json", "jsonl", "xml", "html", "htm",
    "css", "js", "ts", "py", "java", "kt", "c", "h", "cpp", "hpp", "cs", "go", "rs", "rb", "php",
    "swift", "r", "sql", "sh", "bat", "cmd", "ps1", "ini", "cfg", "conf", "toml", "yaml", "yml",
    "srt", "vtt", "smi", "tex", "bib", "ics", "vcf",
];

/// What a file is, as far as it matters for how its text is had.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TextKind {
    /// Text as it is.
    Plain,
    Pdf,
    /// HWP or HWPX.
    Hangul,
    Word,
    Sheet,
    Slides,
}

/// The kind of a file called `name`; `None` for one whose text is not had here. The older files of the
/// office programs (`.doc`) are such.
///
/// A name may be wrong: what the bytes are is found out when they are read.
pub fn text_kind(name: &OsStr) -> Option<TextKind> {
    if rf_preview::pdf::is_named(name) {
        return Some(TextKind::Pdf);
    }
    // A dot file (`.txt`) has no extension.
    let extension = Path::new(name).extension()?;
    let is = |known: &[&str]| known.iter().any(|one| extension.eq_ignore_ascii_case(one));
    let kinds = [
        (&["hwp", "hwpx"][..], TextKind::Hangul),
        (&["docx", "docm"], TextKind::Word),
        (&["xlsx", "xlsm"], TextKind::Sheet),
        (&["pptx", "pptm", "ppsx"], TextKind::Slides),
        (&PLAIN, TextKind::Plain),
    ];
    let kind = kinds.into_iter().find(|(known, _)| is(known));
    kind.map(|(_, kind)| kind)
}

/// Where in a document some words stand.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    Body,
    /// A page, by its number from 1. A paragraph is whole on the page that it begins on.
    Page(u32),
    /// The sheet with this name.
    Sheet(String),
    /// What the cells of this sheet hold, where that is not what they show: `1012345678` for
    /// `01012345678`. Each stands where its cell does in the piece of the sheet.
    Values(String),
    /// A slide, by its number from 1.
    Slide(u32),
    /// What who speaks wrote below that slide.
    Notes(u32),
    Comment,
    /// At the top and the foot of pages, and the notes there.
    HeadFoot,
    /// What somebody took out while changes were tracked.
    Deleted,
    HiddenText,
    /// Who made it, its title, and whatever else a file says of itself.
    Properties,
}

/// Some words that stand at one place. In a sheet the cells of a row are parted by TAB and the rows by a
/// line end, in every piece of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Piece {
    pub place: Place,
    /// The program that the document is of does not show it.
    pub is_hidden: bool,
    pub text: String,
}

/// Something that is in a document, and was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Part {
    /// A file in the file.
    Embedded,
    Chart,
    /// Cells that were taken from another workbook.
    LinkedCells,
    /// What is above, below and beside the text: it is there, and could not be read.
    HeadsAndNotes,
}

/// The words of a document.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentText {
    /// In the order of the document, and after them what stands beside it.
    pub pieces: Vec<Piece>,
    /// There is more of it than as many letters as were asked for.
    pub is_cut: bool,
    /// How many pages, or slides, it has; 0 for a kind without pages.
    pub pages: u32,
    /// The numbers of those, from 1, that show no words: each is a picture, or empty, or damaged.
    pub pages_without_text: Vec<u32>,
    /// How many pictures are in it.
    pub pictures: u32,
    /// Many of its letters are none that anybody knows: its fonts do not tell.
    pub is_unreadable: bool,
    pub not_read: Vec<Part>,
}

impl DocumentText {
    /// What somebody who opens the document reads in it: neither what is hidden nor notes nor comments.
    pub fn seen(&self) -> impl Iterator<Item = &Piece> {
        self.pieces.iter().filter(|piece| piece.is_seen())
    }

    /// Whether something that is hidden, noted or deleted is not in [`seen`](DocumentText::seen). What the
    /// cells of a sheet hold and what a file says of itself does not count: every file has that.
    pub fn leaves_out(&self) -> bool {
        let is_told = |piece: &Piece| {
            !piece.is_seen() && !matches!(piece.place, Place::Values(_) | Place::Properties)
        };
        self.pieces.iter().any(is_told)
    }
}

impl Piece {
    fn is_seen(&self) -> bool {
        !self.is_hidden && !matches!(self.place, Place::Notes(_) | Place::Comment)
    }
}

/// Why the text of a file is not had.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NoText {
    /// It is of a kind that is not read, whatever its name says.
    Kind,
    /// It is locked.
    Password,
    /// It is larger than what is read, or asks for more memory than it may have.
    TooLarge,
    Damaged,
    /// It took too long.
    Slow,
    /// The [`CancelToken`] stopped it.
    Stopped,
    /// The program that reads could not be started, or broke.
    Failed,
}

impl From<NotMade> for NoText {
    fn from(why: NotMade) -> NoText {
        match why {
            NotMade::Password | NotMade::Locked => NoText::Password,
            NotMade::TooLarge | NotMade::TooMuch => NoText::TooLarge,
            NotMade::Cancelled => NoText::Stopped,
            // All of the file is in memory, so what fails is what is in it.
            _ => NoText::Damaged,
        }
    }
}

/// Keeps the pieces of a document as they come, up to as many letters as are wanted of what is seen, and as
/// many of what is not: nothing hidden takes the room of what is shown.
pub(crate) struct Gathered {
    text: DocumentText,
    seen: usize,
    unseen: usize,
    /// The letters so far, and those of them that are none.
    letters: usize,
    strange: usize,
}

impl Gathered {
    pub fn new(most: usize) -> Gathered {
        Gathered {
            text: DocumentText::default(),
            seen: most,
            unseen: most,
            letters: 0,
            strange: 0,
        }
    }

    /// Keeps `text`, which stands at `place`. Lines with nothing at the end of it, or nothing at all, are
    /// not kept.
    pub fn put(&mut self, place: Place, is_hidden: bool, text: &str) {
        let text = text.trim_end();
        if text.trim_start().is_empty() {
            return;
        }
        let mut piece = Piece {
            place,
            is_hidden,
            text: String::new(),
        };
        let left = if piece.is_seen() {
            &mut self.seen
        } else {
            &mut self.unseen
        };
        let (kept, count) = cut(text, *left);
        *left -= count;
        self.text.is_cut |= kept.len() < text.len();
        for letter in kept.chars().filter(|letter| !letter.is_whitespace()) {
            self.letters += 1;
            self.strange += usize::from(is_strange(letter));
        }
        if !kept.is_empty() {
            kept.clone_into(&mut piece.text);
            self.text.pieces.push(piece);
        }
    }

    /// Keeps what `flow` has, which says whether there is more; and tells whether that is anything.
    fn put_flow(&mut self, place: Place, is_hidden: bool, flow: Flow) -> bool {
        self.text.is_cut |= flow.is_cut();
        let text = flow.into_text();
        self.put(place, is_hidden, &text);
        !text.trim().is_empty()
    }

    /// How many letters are still kept of what is seen.
    pub fn left(&self) -> usize {
        self.seen
    }

    /// Nothing more of what is seen is kept. Who stops for that says that there is more.
    pub fn is_full(&self) -> bool {
        self.seen == 0
    }

    pub fn is_cut(&mut self) {
        self.text.is_cut = true;
    }

    /// That `count` letters are on the pages that nobody knows.
    pub fn add_strange(&mut self, count: usize) {
        self.letters += count;
        self.strange += count;
    }

    pub fn set_pages(&mut self, count: usize) {
        self.text.pages = number(count);
    }

    /// That the page `number`, from 1, shows no words.
    pub fn no_text_on(&mut self, number: u32) {
        self.text.pages_without_text.push(number);
    }

    pub fn add_pictures(&mut self, count: usize) {
        self.text.pictures = self.text.pictures.saturating_add(number(count));
    }

    pub fn not_read(&mut self, part: Part) {
        if !self.text.not_read.contains(&part) {
            self.text.not_read.push(part);
        }
    }

    pub fn done(mut self) -> DocumentText {
        // One in ten is a guess: a bullet of an odd font is none of them, a page of one is.
        self.text.is_unreadable = self.strange * 10 > self.letters;
        self.text
    }
}

/// `count` as documents count their pages.
pub(crate) fn number(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// The begin of `text` with no more than `most` letters, and how many it has. One that is put together of
/// several signs is not taken apart.
fn cut(text: &str, most: usize) -> (&str, usize) {
    let Some((mut at, next)) = text.char_indices().nth(most) else {
        return (text, text.chars().count());
    };
    let mut count = most;
    let mut next = next;
    while count > 0 && is_joined(next) {
        (at, next) = text[..at].char_indices().next_back().unwrap_or((0, ' '));
        count -= 1;
    }
    (&text[..at], count)
}

/// Whether `letter` belongs to the one before it: a part of a syllable, or a mark on a letter.
fn is_joined(letter: char) -> bool {
    matches!(
        letter,
        '\u{300}'..='\u{36f}' | '\u{1160}'..='\u{11ff}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}'
    )
}

/// Whether `letter` is one that a file did not tell, or that only its own font knows.
fn is_strange(letter: char) -> bool {
    matches!(
        letter,
        '\u{fffd}' | '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{10fffd}'
    )
}

/// What the bytes of a file say that it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Told {
    Pdf,
    Hangul,
    Word,
    Sheet,
    Slides,
}

/// The words of the document in `bytes`, whatever its name says that it is. See [`TextReader::read`].
fn of_document(
    bytes: Vec<u8>,
    pages: bool,
    most: usize,
    cancel: &CancelToken,
) -> Result<DocumentText, NoText> {
    if cancel.is_cancelled() {
        return Err(NoText::Stopped);
    }
    let mut gathered = Gathered::new(most);
    let told = guarded(|| told(&bytes)).unwrap_or(Err(NoText::Damaged))?;
    let into = &mut gathered;
    let read = guarded(|| match told {
        Told::Pdf => pdf::words(bytes, into, cancel),
        Told::Hangul => document::words_of_hangul(&bytes, pages, into, cancel),
        Told::Word => office::word(&bytes, into, cancel).map_err(NoText::from),
        Told::Sheet => sheet::workbook(&bytes, into, cancel).map_err(NoText::from),
        Told::Slides => office::slides(&bytes, into, cancel).map_err(NoText::from),
    });
    read.unwrap_or(Err(NoText::Damaged))?;
    Ok(gathered.done())
}

fn told(bytes: &[u8]) -> Result<Told, NoText> {
    /// How far into a PDF file its first words may be, in every program that reads one.
    const NEAR: usize = 1024;
    if bytes.starts_with(OLE) {
        let holds = |name: &[u8]| bytes.windows(name.len()).any(|at| at == name);
        let wide = |name: &str| -> Vec<u8> {
            let units = name.encode_utf16();
            units.flat_map(u16::to_le_bytes).collect()
        };
        return if holds(b"HWP Document File") {
            Ok(Told::Hangul)
        } else if holds(&wide("EncryptedPackage")) {
            Err(NoText::Password)
        } else if holds(&wide("FileHeader")) {
            // One of 한글, of which that is gone that says so.
            Err(NoText::Damaged)
        } else {
            Err(NoText::Kind)
        };
    }
    if bytes.starts_with(b"PK") {
        return told_by_parts(bytes);
    }
    let near = &bytes[..bytes.len().min(NEAR)];
    if near.windows(5).any(|at| at == b"%PDF-") {
        return Ok(Told::Pdf);
    }
    match detect_format(bytes) {
        FileFormat::Hwp3 | FileFormat::Hml => Ok(Told::Hangul),
        FileFormat::DrmProtected => Err(NoText::Password),
        FileFormat::Empty => Err(NoText::Damaged),
        _ => Err(NoText::Kind),
    }
}

/// What a zip is, by what it holds.
fn told_by_parts(bytes: &[u8]) -> Result<Told, NoText> {
    let mut parts = Parts::of(bytes)?;
    let names: HashSet<String> = parts.names().collect();
    let has = |begin: &str| names.iter().any(|name| name.starts_with(begin));
    if has("contents/section") || has("contents/content.hpf") {
        return Ok(Told::Hangul);
    }
    let main = parts.main().to_lowercase();
    // Another program's zip, or one of a program whose cells are not XML.
    if !has("[content_types].xml") || names.contains("xl/workbook.bin") {
        return Err(NoText::Kind);
    }
    if !names.contains(&main) {
        return Err(NoText::Damaged);
    }
    match main.split('/').next() {
        Some("word") => Ok(Told::Word),
        Some("xl") => Ok(Told::Sheet),
        Some("ppt") => Ok(Told::Slides),
        _ => Err(NoText::Kind),
    }
}

/// The text of the file in `bytes`, which is text as it is.
fn plain(bytes: Vec<u8>, most: usize, cancel: &CancelToken) -> Result<DocumentText, NoText> {
    /// The most bytes of a letter, in every encoding that is known.
    const WIDEST: u64 = 4;
    let gone = |why: TextError| match why {
        TextError::Cancelled => NoText::Stopped,
        TextError::Changed | TextError::Gone => NoText::Damaged,
    };
    let stream = Box::new(Bytes(Cursor::new(bytes)));
    let mut file = TextFile::open(stream, Way::Told).map_err(gone)?;
    if file.is_bytes() {
        return Err(NoText::Kind);
    }
    // One letter more than is kept tells that there are more.
    let most_bytes = (most as u64 + 1).saturating_mul(WIDEST);
    let (from, end) = (file.start(), file.end());
    let to = end.min(from.saturating_add(most_bytes));
    let text = file.text(from, to, cancel).map_err(gone)?;
    let mut gathered = Gathered::new(most);
    gathered.put(Place::Body, false, &text);
    if to < end {
        gathered.is_cut();
    }
    Ok(gathered.done())
}

/// The bytes of a file as a stream.
struct Bytes(Cursor<Vec<u8>>);

impl fmt::Debug for Bytes {
    // What is written in the file is no business of a log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bytes").finish_non_exhaustive()
    }
}

impl Read for Bytes {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        self.0.read(into)
    }
}

impl Seek for Bytes {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

impl ReadStream for Bytes {}
