//! Looking for files in words: the sentence becomes conditions of the search window.

use jiff::civil::{Date, Weekday};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::answer::small_letters;
use crate::clean::{clean_text, is_line};
use crate::outgoing::{Back, Draft, Fields, Form, Kind, Pen, letters};
use crate::veil::{lifted, lifted_in_expression};
use crate::{Language, Shape, TooMuch, Trouble, Veil, limits};

/// The most letters of a pattern, as in the window.
const LONGEST_PATTERN: usize = 1_000;
/// The years that a date of the window can be of.
const YEARS: std::ops::RangeInclusive<i16> = 1900..=9998;
/// The most that is told of what cannot be done, and the most letters of each.
const MOST_CANNOT: usize = 5;
const LONGEST_CANNOT: usize = 100;

const SHAPE: Shape = Shape {
    name: "find",
    schema: include_str!("schemas/find.json"),
};

/// What the service is told to do.
const WORDS: &str = include_str!("prompts/find.txt");

/// What it is told of the mark that only Windows has.
const SYSTEM: &str = "true when only files of the system are wanted.";
const NO_SYSTEM: &str = "always false, as this computer has no mark for files of the system. A wish for them \
                         belongs into cannot.";

#[derive(Clone, PartialEq, Eq)]
pub struct Wish {
    pub sentence: String,
    /// The day that "last month" is counted from. It goes along, with its weekday.
    pub today: Date,
    /// Whether files can have the mark that Windows gives its own. It goes along too.
    pub is_windows: bool,
    pub language: Language,
}

/// How a pattern for names is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NameBy {
    Wildcards,
    Text,
    Regex,
}

/// The kinds of items that the window offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Items {
    All,
    Files,
    Folders,
    Documents,
    Pictures,
    Videos,
    Audio,
    Archives,
}

/// Which day of a file is looked at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DateBy {
    Modified,
    Created,
}

/// The conditions of a search, all of which hold together. Whether the patterns are any is for the search to
/// say, as for those that are typed.
#[derive(Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "they are boxes of the window, each of which is on or off for itself"
)]
pub struct Conditions {
    pub name: Option<String>,
    pub name_by: NameBy,
    /// What is in the files.
    pub content: Option<String>,
    pub content_regex: bool,
    pub match_case: bool,
    pub kind: Items,
    /// Bytes, both included.
    pub size_min: Option<u64>,
    pub size_max: Option<u64>,
    pub date_by: DateBy,
    /// Both included.
    pub from: Option<Date>,
    pub until: Option<Date>,
    pub readonly: bool,
    pub hidden: bool,
    pub system: bool,
    /// Files of the system were asked for, and this is not Windows, which alone can tell them. It is one more
    /// thing that cannot be done, for the window to say in its own words.
    pub no_system: bool,
    /// The levels of folders below this one. `None`: all.
    pub depth: Option<u32>,
    /// Names of folders that are left out, as patterns. None has a `;`, which stands between them in the window.
    pub excluded: Vec<String>,
    /// What was asked for and is no condition of the window: a few short lines in words of the service.
    pub cannot: Vec<String>,
}

tells_nothing!(Wish, Conditions);

impl Wish {
    pub(crate) fn fits(&self) -> Result<(), TooMuch> {
        let most = limits::FIND_SENTENCE;
        if letters(&self.sentence) > most {
            return Err(TooMuch::Sentence { most });
        }
        Ok(())
    }

    pub(crate) fn write(&self, pen: &mut Pen<'_>) -> Draft {
        let mut asked = Fields::default();
        asked.words("request", pen.sentence(&self.sentence));
        Draft {
            kind: Kind::Sentence,
            system: WORDS
                .replace("[[today]]", &self.today.to_string())
                .replace("[[weekday]]", weekday(self.today))
                .replace(
                    "[[system]]",
                    if self.is_windows { SYSTEM } else { NO_SYSTEM },
                )
                .replace("[[language]]", self.language.name()),
            form: Form {
                shape: Some(&SHAPE),
                most_out: limits::FORM_ANSWER,
                streams: false,
            },
            requests: vec![(asked, limits::FORM_GUESS)],
            back: Back::Find {
                is_windows: self.is_windows,
            },
        }
    }
}

fn weekday(day: Date) -> &'static str {
    match day.weekday() {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    }
}

/// An answer in the form that was asked for.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "they are boxes of the window, each of which is on or off for itself"
)]
struct Said {
    #[serde(deserialize_with = "given")]
    name: Option<String>,
    name_by: NameBy,
    #[serde(deserialize_with = "given")]
    content: Option<String>,
    content_regex: bool,
    match_case: bool,
    kind: Items,
    #[serde(deserialize_with = "given")]
    size_min_bytes: Option<u64>,
    #[serde(deserialize_with = "given")]
    size_max_bytes: Option<u64>,
    date_by: DateBy,
    #[serde(deserialize_with = "given")]
    from: Option<String>,
    #[serde(deserialize_with = "given")]
    until: Option<String>,
    readonly: bool,
    hidden: bool,
    system: bool,
    #[serde(deserialize_with = "given")]
    depth: Option<u32>,
    excluded: Vec<String>,
    cannot: Vec<String>,
}

/// What can be `null` and has to be there all the same: a field that is missing was not left open.
fn given<'de, D: Deserializer<'de>, T: Deserialize<'de>>(field: D) -> Result<Option<T>, D::Error> {
    Option::deserialize(field)
}

/// The conditions in `answer`, or [`Trouble::Unusable`] when one of them is none of the window's: the rest
/// alone would be another search.
pub(crate) fn read(answer: &str, is_windows: bool, veil: &dyn Veil) -> Result<Conditions, Trouble> {
    let mut said: Value = serde_json::from_str(answer).map_err(|_| Trouble::Unusable)?;
    small_letters(&mut said, &["name_by", "kind", "date_by"]);
    let said: Said = serde_json::from_value(said).map_err(|_| Trouble::Unusable)?;
    let (from, until) = (date(said.from)?, date(said.until)?);
    in_order(from, until)?;
    in_order(said.size_min_bytes, said.size_max_bytes)?;
    Ok(Conditions {
        name: pattern(said.name, said.name_by == NameBy::Regex, veil)?,
        name_by: said.name_by,
        content: pattern(said.content, said.content_regex, veil)?,
        content_regex: said.content_regex,
        match_case: said.match_case,
        kind: said.kind,
        size_min: said.size_min_bytes,
        size_max: said.size_max_bytes,
        date_by: said.date_by,
        from,
        until,
        readonly: said.readonly,
        hidden: said.hidden,
        system: said.system && is_windows,
        no_system: said.system && !is_windows,
        depth: said.depth,
        excluded: folders(&said.excluded, veil)?,
        cannot: cannot(&said.cannot, veil),
    })
}

fn in_order<T: PartialOrd>(least: Option<T>, most: Option<T>) -> Result<(), Trouble> {
    match least.zip(most) {
        Some((least, most)) if least > most => Err(Trouble::Unusable),
        _ => Ok(()),
    }
}

/// A day written as `2027-01-01` and in no other way.
fn date(text: Option<String>) -> Result<Option<Date>, Trouble> {
    let Some(text) = text.filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    let is_written_so = text.len() == 10
        && text.bytes().enumerate().all(|(at, letter)| match at {
            4 | 7 => letter == b'-',
            _ => letter.is_ascii_digit(),
        });
    text.parse::<Date>()
        .ok()
        .filter(|day| is_written_so && YEARS.contains(&day.year()))
        .map(Some)
        .ok_or(Trouble::Unusable)
}

/// A pattern of the answer with the hidden names back in it, which is a regular expression or not. It is one
/// line, and all of it can be seen.
fn pattern(
    text: Option<String>,
    is_expression: bool,
    veil: &dyn Veil,
) -> Result<Option<String>, Trouble> {
    let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
        return Ok(None);
    };
    let text = if is_expression {
        lifted_in_expression(veil, &text)
    } else {
        lifted(veil, &text)
    };
    text.filter(|text| is_line(text) && letters(text) <= LONGEST_PATTERN)
        .map(Some)
        .ok_or(Trouble::Unusable)
}

/// The folders that are left out. In the window they stand in one field, with a `;` between them.
fn folders(names: &[String], veil: &dyn Veil) -> Result<Vec<String>, Trouble> {
    let mut all = 0;
    let mut folders = Vec::new();
    for name in names {
        let Some(name) = pattern(Some(name.clone()), false, veil)? else {
            continue;
        };
        all += letters(&name) + 1;
        if name.contains(';') || all > LONGEST_PATTERN + 1 {
            return Err(Trouble::Unusable);
        }
        folders.push(name);
    }
    Ok(folders)
}

/// What is told of the wishes that are no conditions. It is only read, so it is made short and clean where
/// the rest would be refused.
fn cannot(said: &[String], veil: &dyn Veil) -> Vec<String> {
    said.iter()
        .filter_map(|line| {
            let line = veil.lift(&clean_text(line), true).text;
            let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
            let short: String = line.chars().take(LONGEST_CANNOT).collect();
            (!short.is_empty()).then_some(short)
        })
        .take(MOST_CANNOT)
        .collect()
}

#[cfg(test)]
mod tests;
