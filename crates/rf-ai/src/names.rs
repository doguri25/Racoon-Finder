//! Names for files by what is in them.

use jiff::civil::Date;
use serde::Deserialize;
use serde_json::Value;

use crate::outgoing::{Back, Draft, Fields, Form, Kind, Pen, letters};
use crate::veil::lifted;
use crate::{Language, Shape, TooMuch, Trouble, Veil, clean_name, limits};

/// No disk of the three systems has longer names. One that counts bytes says so itself.
const LONGEST_NAME: usize = 255;

const SHAPE: Shape = Shape {
    name: "names",
    schema: include_str!("schemas/names.json"),
};

/// What the service is told to do.
const WORDS: &str = include_str!("prompts/names.txt");

#[derive(Clone, PartialEq, Eq)]
pub struct Wish {
    /// What names the person wants, in their words. Empty: nothing was said.
    pub how: String,
    pub files: Vec<File>,
    pub language: Language,
}

/// A file that wants a name.
#[derive(Clone, PartialEq, Eq)]
pub struct File {
    /// What the app knows it by. It is not sent: the files of a request have numbers from 1 on.
    pub id: u32,
    /// Its name without the ending, and without its folder.
    pub stem: String,
    /// The ending without its dot, or nothing.
    pub extension: String,
    pub changed: Option<Date>,
    pub text: String,
    /// `text` is the beginning of it only. The service is told so, and what may be half of a word or a number
    /// at the end of it stays here. A text that ends where a line does is whole there.
    pub is_cut: bool,
}

/// What is proposed for a file.
#[derive(Clone, PartialEq, Eq)]
pub struct Name {
    /// That of its [`File`].
    pub id: u32,
    /// The new name without its ending, which the file keeps. `None`: nothing is proposed.
    pub stem: Option<String>,
}

tells_nothing!(Wish, File, Name);

/// A file that was sent, as far as the answer needs it. Nothing here goes out.
pub(crate) struct Asked {
    pub id: u32,
    stem: String,
    extension: String,
}

impl Wish {
    pub(crate) fn fits(&self) -> Result<(), TooMuch> {
        let most = limits::RULES_SENTENCE;
        if letters(&self.how) > most {
            return Err(TooMuch::Sentence { most });
        }
        let most = limits::NAMES_FILES;
        if self.files.len() > most {
            return Err(TooMuch::Files { most });
        }
        let most = limits::NAMES_LETTERS;
        if self.files.iter().any(|file| letters(&file.text) > most) {
            return Err(TooMuch::Letters { most });
        }
        Ok(())
    }

    /// A request for every ten files, each with the wish and with the numbers of its own.
    pub(crate) fn write(&self, pen: &mut Pen<'_>) -> Draft {
        let how = pen.sentence(&self.how);
        let requests = self.files.chunks(limits::NAMES_AT_ONCE).map(|files| {
            let mut asked = Fields::default();
            asked.words("wish", how.clone());
            let sent = (1..)
                .zip(files)
                .map(|(number, file)| file.write(number, pen));
            asked.files(sent.collect());
            let guess = limits::NAME_GUESS * u64::try_from(files.len()).unwrap_or(u64::MAX);
            (asked, guess)
        });
        let requests = requests.collect();
        let asked = self.files.iter().map(|file| Asked {
            id: file.id,
            stem: file.stem.clone(),
            extension: file.extension.clone(),
        });
        Draft {
            kind: Kind::Contents,
            system: WORDS.replace("[[language]]", self.language.name()),
            form: Form {
                shape: Some(&SHAPE),
                most_out: limits::NAMES_ANSWER,
                streams: false,
            },
            requests,
            back: Back::Names(asked.collect()),
        }
    }
}

impl File {
    fn write(&self, number: usize, pen: &mut Pen<'_>) -> Fields {
        let stem = pen.put_name(&self.stem);
        let from = stem.start;
        let extension = pen.put_name(&self.extension);
        let changed = self.changed.map_or_else(String::new, |day| day.to_string());
        let changed = pen.put(&changed);
        let text = pen.put_text(&self.text, self.is_cut);
        let mut name = pen.read(&stem).to_owned();
        if !extension.is_empty() {
            name.push('.');
            name.push_str(pen.read(&extension));
        }
        pen.block(name, from, &text);
        let mut sent = Fields::default();
        sent.number("id", number);
        sent.words("stem", stem);
        sent.words("extension", extension);
        sent.words("changed", changed);
        sent.mark("is_cut", self.is_cut);
        sent.words("text", text);
        sent
    }
}

/// An answer in the form that was asked for, but for its lines, each of which is looked at alone.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Said {
    names: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    id: usize,
    stem: Option<String>,
}

/// The names in `answer` for the files `asked`, one for each of them in their order.
///
/// An answer of another form is [`Trouble::Unusable`]. A line in it that is not right is dropped alone, and
/// its file has no proposal then.
pub(crate) fn read(answer: &str, asked: &[Asked], veil: &dyn Veil) -> Result<Vec<Name>, Trouble> {
    let said: Said = serde_json::from_str(answer).map_err(|_| Trouble::Unusable)?;
    let mut stems: Vec<Option<String>> = vec![None; asked.len()];
    let mut times = vec![0_usize; asked.len()];
    for line in said.names {
        let Ok(Line { id, stem }) = serde_json::from_value(line) else {
            continue;
        };
        let Some(at) = id.checked_sub(1).filter(|at| *at < asked.len()) else {
            continue;
        };
        times[at] += 1;
        stems[at] = stem.and_then(|stem| asked[at].proposal(&stem, veil));
    }
    let names = asked.iter().zip(stems).zip(times);
    Ok(names
        .map(|((file, stem), times)| Name {
            id: file.id,
            // Of two names for one file nobody knows which was meant.
            stem: stem.filter(|_| times == 1),
        })
        .collect())
}

impl Asked {
    /// This file without a proposal.
    pub fn without_name(&self) -> Name {
        Name {
            id: self.id,
            stem: None,
        }
    }

    /// `stem` with the hidden names back in it, as the new name of this file, when a file can have it.
    fn proposal(&self, stem: &str, veil: &dyn Veil) -> Option<String> {
        let stem = lifted(veil, stem)?;
        let stem = self.without_ending(&stem);
        // Nothing comes behind the name of a file without an ending, so what stands behind a dot in it would be
        // one: a text that an order in it has called `a.bat` is run by a click.
        let gives_an_ending = self.extension.is_empty() && stem.contains('.');
        let is_good = !stem.contains(['/', '\\', ':'])
            && !gives_an_ending
            && !is_device(stem)
            && letters(stem) <= LONGEST_NAME;
        clean_name(stem, &self.stem).filter(|_| is_good)
    }

    /// `stem` without the ending of the file, which the app puts behind it, should it be written along.
    fn without_ending<'a>(&self, stem: &'a str) -> &'a str {
        if self.extension.is_empty() {
            return stem;
        }
        match stem.rsplit_once('.') {
            Some((before, ending)) if ending.eq_ignore_ascii_case(&self.extension) => before,
            _ => stem,
        }
    }
}

/// Whether Windows takes `name` for one of its devices, with any ending.
fn is_device(name: &str) -> bool {
    let name = name.split('.').next().unwrap_or_default().trim_end();
    let port = |kind: &str| {
        let number = name
            .get(..kind.len())
            .filter(|start| start.eq_ignore_ascii_case(kind))
            .and_then(|_| name.get(kind.len()..));
        number.is_some_and(|number| {
            let mut letters = number.chars();
            matches!(letters.next(), Some('1'..='9' | '¹' | '²' | '³')) && letters.next().is_none()
        })
    };
    ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(|device| name.eq_ignore_ascii_case(device))
        || port("COM")
        || port("LPT")
}

#[cfg(test)]
mod tests;
