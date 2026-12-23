//! What a text is, for the eye ([`shown`]): its lines in pieces, each with what it means
//! ([`Tone`]), or the cells of a table.
//!
//! Nothing here knows of colours or fonts: whoever shows it gives each tone its own. The letters
//! of a file stay what they are, whatever is made of them: what cannot be told apart shows as it
//! is written.
//!
//! - Code has its words told apart ([`Reader`]), and data that is written without line breaks is
//!   set in lines ([`tidy`]).
//! - A document (Markdown) has its parts ([`marked`]). It reads nothing else: a picture in it is
//!   only named.
//! - A list of values (CSV) is a table ([`table`]).
//! - What is no text shows its bytes ([`hex`]).

mod code;
pub mod hex;
mod languages;
mod marked;
mod table;
mod tidy;

pub use code::Reader;
pub use languages::Language;
pub use table::{MOST_COLUMNS, MOST_ROWS, Table};

/// The most pieces of a line that differ; what follows them is one more.
pub const MOST_SPANS: usize = 400;
/// The most letters of a line; `…` stands for the rest.
pub const MOST_LETTERS: usize = 2_000;
/// How many blanks a tab is.
const TAB: &str = "    ";

/// What a text shows as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    Lines(Vec<Line>),
    Table(Table),
}

/// How a line shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// Letters that are all as wide.
    #[default]
    Code,
    /// A paragraph of a document.
    Text,
    /// A heading, of the level 1 to 6.
    Heading(u8),
    /// A rule across, without letters.
    Rule,
}

/// A line, which may be longer than there is room.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub kind: Kind,
    /// How many lists it is in.
    pub indent: u8,
    pub quoted: bool,
    pub spans: Vec<Span>,
}

impl Line {
    /// Its letters.
    pub fn text(&self) -> String {
        self.spans.iter().map(|span| span.text.as_str()).collect()
    }

    /// With tabs as blanks, and no longer than [`MOST_LETTERS`].
    fn within(mut self) -> Line {
        let mut left = MOST_LETTERS;
        for (at, span) in self.spans.iter_mut().enumerate() {
            if let Some((end, _)) = span.text.char_indices().nth(left) {
                span.text.truncate(end);
                span.text.push('…');
                self.spans.truncate(at + 1);
                break;
            }
            left -= span.text.chars().count();
        }
        for span in &mut self.spans {
            if span.text.contains('\t') {
                span.text = span.text.replace('\t', TAB);
            }
        }
        self
    }
}

/// What `text` shows as, the text of a file called `name`, or its first part when it is not
/// `whole`.
pub fn shown(name: &str, text: &str, whole: bool) -> Shown {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // As old Macs ended their lines.
    let set = (!text.contains('\n') && text.contains('\r')).then(|| text.replace('\r', "\n"));
    let text = set.as_deref().unwrap_or(text);
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    let ending = ending.to_lowercase();
    let lines = match ending.as_str() {
        "md" | "markdown" | "mkd" => marked::lines(text),
        "csv" | "tsv" | "tab" => match table::read(text, whole) {
            Some(table) => return Shown::Table(table),
            None => coded(None, text),
        },
        _ => {
            let first = text.lines().next().unwrap_or_default();
            let language = Language::of(name, first);
            let set = match ending.as_str() {
                "json" | "webmanifest" | "geojson" | "ipynb" => tidy::json(text),
                "xml" | "svg" | "plist" | "xsd" | "xsl" | "xslt" | "rss" | "atom" | "xaml"
                | "resx" | "config" => tidy::xml(text),
                _ if first.starts_with("<?xml") => tidy::xml(text),
                _ => None,
            };
            coded(language, set.as_deref().unwrap_or(text))
        }
    };
    Shown::Lines(lines.into_iter().map(Line::within).collect())
}

/// The lines of `text`, with the words of `language` told apart.
fn coded(language: Option<&'static Language>, text: &str) -> Vec<Line> {
    let mut reader = language.map(Reader::new);
    let line = |line: &str| {
        let spans = match &mut reader {
            Some(reader) => reader.line(line),
            None => Pieces::new(line).all(),
        };
        Line {
            spans,
            ..Line::default()
        }
    };
    text.lines().map(line).collect()
}

/// How many letters wide `text` is where all are as wide: a letter of Korean, Chinese or Japanese
/// is two.
fn width(text: &str) -> usize {
    text.chars().map(wide).sum()
}

fn wide(letter: char) -> usize {
    match u32::from(letter) {
        0..=0x1f | 0x300..=0x36f | 0x200b..=0x200f | 0xfe00..=0xfe0f => 0,
        0x1100..=0x115f
        | 0x2e80..=0xa4cf
        | 0xac00..=0xd7a3
        | 0xf900..=0xfaff
        | 0xfe30..=0xfe6f
        | 0xff00..=0xff60
        | 0xffe0..=0xffe6
        | 0x1f300..=0x1f64f
        | 0x1f900..=0x1f9ff
        | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}

/// What a piece of a text means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    Plain,
    Comment,
    /// Letters between quotes.
    Letters,
    Number,
    /// A word of the language.
    Keyword,
    /// The name of a tag, a key or a variable.
    Tag,
    /// What leads elsewhere.
    Link,
    /// Code in a document.
    Code,
    /// What only helps the rest: a place in a file, a mark of a list.
    Quiet,
}

/// How the letters of a piece stand out in a document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    pub struck: bool,
}

/// A piece of a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub tone: Tone,
    pub look: Look,
}

impl Span {
    pub fn new(text: impl Into<String>, tone: Tone) -> Span {
        Span {
            text: text.into(),
            tone,
            look: Look::default(),
        }
    }
}

/// Collects the pieces of `line` from left to right.
struct Pieces<'a> {
    line: &'a str,
    /// Up to where there are pieces.
    done: usize,
    spans: Vec<Span>,
}

impl<'a> Pieces<'a> {
    fn new(line: &'a str) -> Pieces<'a> {
        Pieces {
            line,
            done: 0,
            spans: Vec::new(),
        }
    }

    /// What is before `from` and has no tone yet is plain; from there up to `to` it has `tone`.
    fn put(&mut self, from: usize, to: usize, tone: Tone) {
        self.add(from, Tone::Plain);
        self.add(to, tone);
    }

    fn add(&mut self, to: usize, tone: Tone) {
        let Some(text) = self.line.get(self.done..to).filter(|text| !text.is_empty()) else {
            return;
        };
        self.done = to;
        let tone = if self.spans.len() == MOST_SPANS {
            Tone::Plain
        } else {
            tone
        };
        let full = self.spans.len() > MOST_SPANS;
        match self.spans.last_mut() {
            Some(last) if last.tone == tone || full => last.text.push_str(text),
            _ => self.spans.push(Span::new(text, tone)),
        }
    }

    fn all(mut self) -> Vec<Span> {
        self.add(self.line.len(), Tone::Plain);
        self.spans
    }
}
