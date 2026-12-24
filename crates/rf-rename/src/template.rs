//! Texts with variables in them: `{taken:yyyy-MM-dd}_{n:001}`. A brace that is one is written twice
//! (`{{`).

use std::ffi::OsStr;
use std::fmt::Write as _;

use rf_core::Moment;
use rf_vfs::composed;

use crate::apply::{Item, joined};
use crate::rule::{MAX_TEXT, Problem};

/// What a template may take from an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Variable {
    /// The name the item has, without its extension.
    Name,
    /// The extension it has.
    Extension,
    /// The name of the folder it is in.
    Parent,
    /// Its number in the list.
    Number,
    Modified,
    Created,
    /// When a photo was taken.
    Taken,
    Camera,
    /// The width of a picture or a video in pixels.
    Width,
    Height,
    /// The title of a song.
    Title,
    Artist,
    Album,
    /// The number of a song in its album.
    Track,
}

impl Variable {
    /// All of them, in the order a menu shows them.
    pub const ALL: [Variable; 14] = [
        Variable::Name,
        Variable::Extension,
        Variable::Parent,
        Variable::Number,
        Variable::Modified,
        Variable::Created,
        Variable::Taken,
        Variable::Camera,
        Variable::Width,
        Variable::Height,
        Variable::Title,
        Variable::Artist,
        Variable::Album,
        Variable::Track,
    ];

    /// What is written between the braces for it, the same in every language.
    pub fn word(self) -> &'static str {
        match self {
            Variable::Name => "name",
            Variable::Extension => "ext",
            Variable::Parent => "parent",
            Variable::Number => "n",
            Variable::Modified => "modified",
            Variable::Created => "created",
            Variable::Taken => "taken",
            Variable::Camera => "camera",
            Variable::Width => "width",
            Variable::Height => "height",
            Variable::Title => "title",
            Variable::Artist => "artist",
            Variable::Album => "album",
            Variable::Track => "track",
        }
    }

    /// Whether the file has to be read for it.
    pub fn needs_file(self) -> bool {
        match self {
            Variable::Name
            | Variable::Extension
            | Variable::Parent
            | Variable::Number
            | Variable::Modified
            | Variable::Created => false,
            Variable::Taken
            | Variable::Camera
            | Variable::Width
            | Variable::Height
            | Variable::Title
            | Variable::Artist
            | Variable::Album
            | Variable::Track => true,
        }
    }
}

/// How the value of a variable is written.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Format {
    /// As it is.
    Plain,
    /// The number `start` for the first item and `step` more for each one after it, with zeros before
    /// it until it has `digits`.
    Count {
        start: u32,
        step: u32,
        digits: usize,
    },
    /// With zeros before it until it has so many digits.
    Digits(usize),
    Date(Vec<Bit>),
}

/// A bit of a date.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Bit {
    Text(char),
    /// The letter that stands for it, and how often it is written: `MM`.
    Part(char, usize),
}

/// A bit of a template.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    Text(String),
    Value(Variable, Format),
}

/// A text with its variables found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Template(Vec<Piece>);

/// Why there is no value for an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Without {
    /// The item has none.
    Lacks(Variable),
    /// Its file has not been read yet.
    Reading,
}

impl Template {
    pub(crate) fn new(text: &str) -> Result<Template, Problem> {
        if text.chars().nth(MAX_TEXT).is_some() {
            return Err(Problem::TooLong);
        }
        let mut pieces = Vec::new();
        let mut plain = String::new();
        // Names are on their way through the rules with their letters joined.
        let text = joined(text);
        let mut rest = &*text;
        while let Some(at) = rest.find(['{', '}']) {
            let (before, brace) = rest.split_at(at);
            plain.push_str(before);
            let twice = ["{{", "}}"].iter().any(|two| brace.starts_with(two));
            if twice {
                plain.push_str(&brace[..1]);
                rest = &brace[2..];
                continue;
            }
            let inside = brace.strip_prefix('{').ok_or(Problem::OpenBrace)?;
            let (inside, after) = inside.split_once('}').ok_or(Problem::OpenBrace)?;
            if inside.contains('{') {
                return Err(Problem::OpenBrace);
            }
            // `${1}` is a group of an expression, which is none of this.
            if plain.ends_with('$') && digits(inside).is_some() {
                let _ = write!(plain, "{{{inside}}}");
                rest = after;
                continue;
            }
            if !plain.is_empty() {
                pieces.push(Piece::Text(std::mem::take(&mut plain)));
            }
            pieces.push(value(inside)?);
            rest = after;
        }
        plain.push_str(rest);
        if !plain.is_empty() {
            pieces.push(Piece::Text(plain));
        }
        Ok(Template(pieces))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The variables in it.
    pub(crate) fn asks(&self) -> impl Iterator<Item = Variable> {
        self.0.iter().filter_map(|piece| match piece {
            Piece::Text(_) => None,
            Piece::Value(variable, _) => Some(*variable),
        })
    }

    /// The texts between them.
    pub(crate) fn texts(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|piece| match piece {
            Piece::Text(text) => Some(text.as_str()),
            Piece::Value(..) => None,
        })
    }

    /// The text of it for `item`, the one at place `at` of the list. Each piece goes through `put`, which
    /// is told whether it is a value.
    pub(crate) fn fill(
        &self,
        item: &Item<'_>,
        at: usize,
        mut put: impl FnMut(&str, bool),
    ) -> Result<(), Without> {
        for piece in &self.0 {
            match piece {
                Piece::Text(text) => put(text, false),
                Piece::Value(variable, format) => {
                    put(&clean(&shown(*variable, format, item, at)?), true);
                }
            }
        }
        Ok(())
    }

    /// [`Template::fill`] as one text.
    pub(crate) fn text(&self, item: &Item<'_>, at: usize) -> Result<String, Without> {
        let mut out = String::new();
        self.fill(item, at, |text, _| out.push_str(text))?;
        Ok(out)
    }
}

/// The variable that `inside`, the text between two braces, asks for.
fn value(inside: &str) -> Result<Piece, Problem> {
    let (word, format) = match inside.split_once(':') {
        Some((word, format)) => (word, Some(format)),
        None => (inside, None),
    };
    let word = word.trim();
    let known = |variable: &Variable| variable.word().eq_ignore_ascii_case(word);
    let Some(variable) = Variable::ALL.into_iter().find(known) else {
        return Err(Problem::UnknownVariable(word.to_owned()));
    };
    let bad = || Problem::BadFormat(variable.word().to_owned());
    let format = match variable {
        Variable::Number => count(format.unwrap_or("1")).ok_or_else(bad)?,
        Variable::Modified | Variable::Created | Variable::Taken => {
            Format::Date(date(format.unwrap_or("yyyy-MM-dd")).ok_or_else(bad)?)
        }
        Variable::Width | Variable::Height | Variable::Track => match format {
            Some(format) => Format::Digits(digits(format).ok_or_else(bad)?),
            None => Format::Plain,
        },
        _ if format.is_some() => return Err(bad()),
        _ => Format::Plain,
    };
    Ok(Piece::Value(variable, format))
}

/// How many digits `text` has, which is nothing else: `001` stands for three.
fn digits(text: &str) -> Option<usize> {
    let all = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    (all && text.len() <= 20).then_some(text.len())
}

/// The counting that `text` shows the beginning of: `001`, or `10+5`.
fn count(text: &str) -> Option<Format> {
    let (start, step) = text.split_once('+').unwrap_or((text, "1"));
    digits(step)?;
    Some(Format::Count {
        digits: digits(start)?,
        start: start.parse().ok()?,
        step: step.parse().ok()?,
    })
}

/// The bits of the date that `text` writes: `yyyy-MM-dd HH.mm.ss`. `None` when a letter in it stands for
/// nothing, or too often.
fn date(text: &str) -> Option<Vec<Bit>> {
    let mut bits: Vec<Bit> = Vec::new();
    for letter in text.chars() {
        if !letter.is_ascii_alphabetic() {
            bits.push(Bit::Text(letter));
            continue;
        }
        match bits.last_mut() {
            Some(Bit::Part(last, times)) if *last == letter => *times += 1,
            _ => bits.push(Bit::Part(letter, 1)),
        }
    }
    let known = |bit: &Bit| match bit {
        Bit::Text(_) => true,
        Bit::Part('y', times) => matches!(times, 2 | 4),
        Bit::Part('M' | 'd' | 'H' | 'm' | 's', times) => matches!(times, 1 | 2),
        Bit::Part(..) => false,
    };
    (!bits.is_empty() && bits.iter().all(known)).then_some(bits)
}

/// `moment` as `bits` write it.
fn dated(moment: Moment, bits: &[Bit]) -> String {
    let mut out = String::new();
    for bit in bits {
        let (part, times) = match *bit {
            Bit::Text(letter) => {
                out.push(letter);
                continue;
            }
            Bit::Part(part, times) => (part, times),
        };
        let number = match part {
            'y' if times == 2 => moment.year % 100,
            'y' => moment.year,
            'M' => moment.month.into(),
            'd' => moment.day.into(),
            'H' => moment.hour.into(),
            'm' => moment.minute.into(),
            _ => moment.second.into(),
        };
        let _ = write!(out, "{number:0times$}");
    }
    out
}

/// Number `at` of a list that begins with `start` and goes up by `step`, in `digits` digits.
pub(crate) fn numbered(start: u32, step: u32, digits: usize, at: usize) -> String {
    let at = u64::try_from(at).unwrap_or(u64::MAX);
    let number = at.saturating_mul(step.into()).saturating_add(start.into());
    format!("{number:0digits$}")
}

/// The value of `variable` for `item`, number `at` of the list, written as `format` says.
fn shown(
    variable: Variable,
    format: &Format,
    item: &Item<'_>,
    at: usize,
) -> Result<String, Without> {
    let number = |number: u32| match format {
        Format::Digits(digits) => format!("{number:0digits$}"),
        _ => number.to_string(),
    };
    let when = |moment: Moment| match format {
        Format::Date(bits) => dated(moment, bits),
        _ => String::new(),
    };
    let text = |text: &Option<Box<str>>| text.as_deref().map(str::to_owned);
    let (stem, extension) = split(item.name.to_str().unwrap_or_default(), item.is_dir);
    let told = match variable {
        Variable::Name => return Ok(stem.to_owned()),
        Variable::Extension => return Ok(extension.unwrap_or_default().to_owned()),
        Variable::Parent => Some(item.parent.to_owned()),
        Variable::Number => match *format {
            Format::Count {
                start,
                step,
                digits,
            } => Some(numbered(start, step, digits, at)),
            _ => None,
        },
        Variable::Modified => item.modified.map(when),
        Variable::Created => item.created.map(when),
        _ => {
            let facts = item.facts.ok_or(Without::Reading)?;
            match variable {
                Variable::Taken => facts.taken.map(when),
                Variable::Camera => text(&facts.camera),
                Variable::Width => facts.size.map(|(width, _)| number(width)),
                Variable::Height => facts.size.map(|(_, height)| number(height)),
                Variable::Title => text(&facts.title),
                Variable::Artist => text(&facts.artist),
                Variable::Album => text(&facts.album),
                _ => facts.track.map(number),
            }
        }
    };
    told.filter(|told| !told.trim().is_empty())
        .ok_or(Without::Lacks(variable))
}

/// The name before the dot of the extension of `name`, and the extension. A folder has none, nor has a
/// name that begins with its only dot, or ends with it.
pub(crate) fn split(name: &str, is_dir: bool) -> (&str, Option<&str>) {
    let at = name.rfind('.').filter(|at| *at > 0 && !is_dir);
    match at.map(|at| (&name[..at], &name[at + 1..])) {
        Some((stem, extension)) if !extension.is_empty() => (stem, Some(extension)),
        _ => (name, None),
    }
}

/// Whether some system takes `letter` in no name.
pub(crate) fn is_sign(letter: char) -> bool {
    matches!(letter, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || letter.is_control()
}

/// The value `text` as it may be in a name: `AC/DC` is `AC_DC`.
fn clean(text: &str) -> String {
    let text: String = text
        .trim()
        .chars()
        .map(|letter| if is_sign(letter) { '_' } else { letter })
        .collect();
    match composed(OsStr::new(&text)).map(std::ffi::OsString::into_string) {
        Some(Ok(joined)) => joined,
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problem(text: &str) -> Option<Problem> {
        Template::new(text).err()
    }

    #[test]
    fn a_template_that_cannot_be_read_says_why() {
        assert_eq!(problem("a{"), Some(Problem::OpenBrace));
        assert_eq!(problem("a}b"), Some(Problem::OpenBrace));
        assert_eq!(problem("{na{n}}"), Some(Problem::OpenBrace));
        assert_eq!(
            problem("{when}"),
            Some(Problem::UnknownVariable("when".into()))
        );
        assert_eq!(problem("{}"), Some(Problem::UnknownVariable(String::new())));
        for bad in ["{n:}", "{n:a}", "{n:1+}", "{n:99999999999}"] {
            assert_eq!(problem(bad), Some(Problem::BadFormat("n".into())), "{bad}");
        }
        for bad in ["{taken:}", "{taken:yyy}", "{taken:YYYY}", "{taken:MMM}"] {
            assert_eq!(
                problem(bad),
                Some(Problem::BadFormat("taken".into())),
                "{bad}"
            );
        }
        assert_eq!(
            problem("{title:2}"),
            Some(Problem::BadFormat("title".into()))
        );
        assert_eq!(problem(&"a".repeat(MAX_TEXT)), None);
        assert_eq!(problem(&"a".repeat(MAX_TEXT + 1)), Some(Problem::TooLong));
    }

    #[test]
    fn a_name_is_split_at_its_last_dot() {
        assert_eq!(split("a.tar.gz", false), ("a.tar", Some("gz")));
        assert_eq!(split(".gitignore", false), (".gitignore", None));
        assert_eq!(split("a.", false), ("a.", None));
        assert_eq!(split("v1.2", true), ("v1.2", None));
        assert_eq!(split("a", false), ("a", None));
    }

    #[test]
    fn a_list_is_counted_as_its_first_number_shows() {
        assert_eq!(numbered(1, 1, 3, 0), "001");
        assert_eq!(numbered(10, 5, 1, 2), "20");
        assert_eq!(numbered(998, 1, 3, 2), "1000");
    }
}
