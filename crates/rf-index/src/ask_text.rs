//! What was typed as a question ([`read_ask`]).
//!
//! Words with spaces between them have all to be in a name. `"…"` keeps the spaces of a phrase, `!` in front
//! of a word leaves out what has it, and a `|` between two takes either of them. A `*` stands for anything
//! and a `?` for one letter, and the word is the whole name then. A word with a `/` or a `\` goes over the
//! folders in the path. And there are conditions: `ext:hwp,pdf`, `size:>10mb`, `dm:thisweek`, `path:school`,
//! `file:` and `folder:`.
//!
//! Nothing that is typed is an error. A condition that cannot be read is looked for as a name, and told. So
//! are the paths of a long list that was pasted, from the 62nd on.

use std::time::SystemTime;

use jiff::Span;
use jiff::civil::Date;

use crate::above::MOST_WORDS;
use crate::ask::{AnyOf, Ask, Part};
use crate::keys_ko::{is_lone, without_last};
use crate::names::folded;
use crate::store::ItemKind;

/// The sizes and days as the app reads them in its other fields, in the words of the user and with their
/// time zone.
pub trait Reads {
    /// The bytes that `text` says.
    fn size(&self, text: &str) -> Option<u64>;
    /// When the days begin that `text` says, and when the next one after them does. It reads a day
    /// (`2026-10-01`), a month (`2026-10`) and a year at least.
    fn days(&self, text: &str) -> Option<(Option<SystemTime>, Option<SystemTime>)>;
    /// The day it is now.
    fn today(&self) -> Date;
}

/// A question as it was read.
#[derive(Clone, Debug, Default)]
pub struct Asked {
    pub ask: Ask,
    /// The conditions whose values could not be read, and the words of the path that are too many for one
    /// question, as they were typed. They are looked for as names.
    pub wrong: Vec<String>,
}

/// From where on, and before where. Either end may be open.
type Between<T> = (Option<T>, Option<T>);

/// What `text` asks for. `composing` is what an input method has not finished yet, and comes behind it: a
/// letter that is no syllable yet is left out, and of a syllable the last consonant may still be the first
/// one of the next, so that it is looked for without it too.
pub fn read_ask(text: &str, composing: &str, reads: &dyn Reads) -> Asked {
    let composing = composing.trim_end_matches(is_lone);
    let whole = format!("{text}{composing}");
    let mut letters = composing.chars();
    let open = letters
        .next_back()
        .and_then(without_last)
        .and_then(|last| tokens(&format!("{text}{}{last}", letters.as_str())).pop());
    let mut groups: Vec<Vec<Token>> = Vec::new();
    for token in tokens(&whole) {
        match groups.last_mut() {
            Some(group) if token.joined => group.push(token),
            _ => groups.push(vec![token]),
        }
    }
    let mut asked = Asked::default();
    let last = groups.len().saturating_sub(1);
    let mut paths = MOST_WORDS;
    for (at, group) in groups.into_iter().enumerate() {
        asked.take(
            group,
            open.clone().filter(|_| at == last),
            &mut paths,
            reads,
        );
    }
    asked
}

/// What stands between two spaces, or beside a `|`.
#[derive(Clone, Debug, Default)]
struct Token {
    /// Without the quotes.
    text: String,
    /// How much of it there is before the first quote: only there is a condition named.
    unquoted: Option<usize>,
    /// Whether a `*` or a `?` in it was not quoted.
    wild: bool,
    not: bool,
    /// Whether there is a `|` between it and the one before.
    joined: bool,
}

impl Token {
    /// The name of the condition that it is, in small letters, and its value.
    fn condition(&self) -> Option<(String, &str)> {
        let named = &self.text[..self.unquoted.unwrap_or(self.text.len())];
        let (name, _) = named.split_once(':')?;
        let value = &self.text[name.len() + 1..];
        let name = name.to_ascii_lowercase();
        ["ext", "size", "dm", "path", "file", "folder"]
            .contains(&name.as_str())
            .then_some((name, value))
    }

    /// The same without the name of its condition.
    fn value(&self) -> Option<Token> {
        let (_, value) = self.condition()?;
        let named = self.text.len() - value.len();
        Some(Token {
            text: value.to_owned(),
            unquoted: self.unquoted.map(|unquoted| unquoted - named),
            ..self.clone()
        })
    }

    /// The word that it looks for.
    fn word(&self) -> Part {
        if self.text.contains(['/', '\\']) {
            in_path(&self.text)
        } else if self.wild {
            Part::Like(self.text.split('*').map(folded).collect())
        } else {
            Part::Has(folded(&self.text))
        }
    }
}

fn in_path(text: &str) -> Part {
    Part::InPath(folded(text).replace('\\', "/"))
}

fn tokens(text: &str) -> Vec<Token> {
    let mut all: Vec<Token> = Vec::new();
    let mut token = Token::default();
    let mut joined = false;
    let mut end = |token: &mut Token, joined: bool| {
        let token = std::mem::take(token);
        let is_word = !token.text.is_empty();
        if is_word {
            let joined = joined && !all.is_empty();
            all.push(Token { joined, ..token });
        }
        is_word
    };
    let mut quoted = false;
    for sign in text.chars() {
        match sign {
            '"' => {
                quoted = !quoted;
                token.unquoted.get_or_insert(token.text.len());
            }
            _ if quoted => token.text.push(sign),
            '|' => {
                end(&mut token, joined);
                joined = true;
            }
            _ if sign.is_whitespace() => {
                if end(&mut token, joined) {
                    joined = false;
                }
            }
            // It is of the whole group, and a letter of any word behind the first.
            '!' if token.text.is_empty() && token.unquoted.is_none() && !token.not && !joined => {
                token.not = true;
            }
            _ => {
                token.wild |= matches!(sign, '*' | '?');
                token.text.push(sign);
            }
        }
    }
    end(&mut token, joined);
    all
}

impl Asked {
    /// Takes in words of which one is enough. `open` is how the last of them may turn out to be, and
    /// `paths` how many words of the path there is room for.
    fn take(
        &mut self,
        mut group: Vec<Token>,
        mut open: Option<Token>,
        paths: &mut usize,
        reads: &dyn Reads,
    ) {
        if let [token] = group.as_mut_slice() {
            if self.take_kind(token) {
                // What is behind it is a word of its own.
                open = open.and_then(|open| open.value());
            }
            if self.take_condition(token, reads) {
                return;
            }
        }
        let not = group.first().is_some_and(|token| token.not);
        let mut parts: Vec<Part> = Vec::new();
        for token in &group {
            let (more, is_wrong) = parts_of(token, paths);
            if is_wrong {
                self.wrong.push(token.text.clone());
            }
            parts.extend(more);
        }
        // Of what is left out, no more is than what is there by now.
        if let Some(open) = open.filter(|_| !not) {
            for part in parts_of(&open, paths).0 {
                if !parts.contains(&part) {
                    parts.push(part);
                }
            }
        }
        if !parts.is_empty() {
            self.ask.all.push(AnyOf { parts, not });
        }
    }

    /// Takes in a `file:` or a `folder:`, and leaves what is behind it in `token`. Whether it was one.
    fn take_kind(&mut self, token: &mut Token) -> bool {
        let Some((name, value)) = token.condition() else {
            return false;
        };
        let kinds: &[ItemKind] = match (name.as_str(), token.not) {
            ("file", false) => &[ItemKind::Folder, ItemKind::Link],
            ("folder", false) => &[ItemKind::File, ItemKind::Link],
            ("file", true) if value.is_empty() => &[ItemKind::File],
            ("folder", true) if value.is_empty() => &[ItemKind::Folder],
            _ => return false,
        };
        for kind in kinds {
            if !self.ask.not_kinds.contains(kind) {
                self.ask.not_kinds.push(*kind);
            }
        }
        if let Some(value) = token.value() {
            *token = value;
        }
        true
    }

    /// Takes in a condition that is none of the name or the path. `false` if it is to be looked for as one.
    fn take_condition(&mut self, token: &Token, reads: &dyn Reads) -> bool {
        // What is not typed to its end asks for nothing yet.
        if token.text.is_empty() {
            return true;
        }
        let Some((name, value)) = token.condition() else {
            return false;
        };
        let is_begun = !value.trim_matches(['<', '>', '=', '.']).is_empty();
        if !is_begun && name != "path" {
            return true;
        }
        if token.not {
            return false;
        }
        match name.as_str() {
            "ext" => {
                let extensions = extensions(value);
                if !extensions.is_empty() {
                    self.ask.extensions.push(extensions);
                }
            }
            "size" => {
                let bytes = |text: &str| {
                    let size = reads.size(text)?;
                    Some((Some(size), Some(size.saturating_add(1))))
                };
                let Some((least, until)) = between(value, &bytes) else {
                    return false;
                };
                let most = until.map(|until| until.saturating_sub(1));
                // Below 0 bytes there is nothing.
                let least = if until == Some(0) { Some(1) } else { least };
                narrow(&mut self.ask.size, (least, most));
            }
            "dm" => {
                let Some(days) = between(value, &|text| days(text, reads)) else {
                    return false;
                };
                narrow(&mut self.ask.modified, days);
            }
            _ => return false,
        }
        true
    }
}

/// What `token` looks for in a name or a path, and whether that is told ([`Asked::wrong`]): it is a condition
/// that is none of them, or a word of the path when there is no room for one in `paths`.
fn parts_of(token: &Token, paths: &mut usize) -> (Vec<Part>, bool) {
    let (parts, is_wrong) = match token.condition() {
        Some((name, "")) if name == "path" => (vec![], false),
        Some((name, value)) if name == "path" => (vec![in_path(value)], false),
        // Beside a `!` or a `|` an extension is the end of a name.
        Some((name, value)) if name == "ext" => {
            let like = |extension| Part::Like(vec![String::new(), format!(".{extension}")]);
            (extensions(value).into_iter().map(like).collect(), false)
        }
        Some(_) => (vec![token.word()], true),
        None => (vec![token.word()], false),
    };
    if !matches!(parts.as_slice(), [Part::InPath(_)]) {
        return (parts, is_wrong);
    }
    match paths.checked_sub(1) {
        Some(left) => {
            *paths = left;
            (parts, is_wrong)
        }
        None => (vec![Part::Has(folded(&token.text))], true),
    }
}

fn extensions(value: &str) -> Vec<String> {
    value
        .split([';', ','])
        .map(|one| folded(one.trim().trim_start_matches('*').trim_start_matches('.')))
        .filter(|one| !one.is_empty())
        .collect()
}

/// What `text` says with a sign before it (`>`, `>=`, `<`, `<=`, `=`) or with `..` between two values; `read`
/// gives where one value begins and where the next one does.
fn between<T: Copy>(text: &str, read: &dyn Fn(&str) -> Option<Between<T>>) -> Option<Between<T>> {
    if let Some((first, last)) = text.split_once("..") {
        let end = |text: &str| match text.trim() {
            "" => Some((None, None)),
            text => read(text),
        };
        return Some((end(first)?.0, end(last)?.1));
    }
    let sign = |sign: &'static str| Some((sign, text.strip_prefix(sign)?));
    let Some((sign, value)) = [">=", "<=", ">", "<", "="].into_iter().find_map(sign) else {
        return read(text);
    };
    let (from, until) = read(value.trim())?;
    Some(match sign {
        ">=" => (from, None),
        "<=" => (None, until),
        ">" => (until, None),
        "<" => (None, from),
        _ => (from, until),
    })
}

/// The days that `text` says: a word for those around today, or whatever `reads` reads.
fn days(text: &str, reads: &dyn Reads) -> Option<Between<SystemTime>> {
    let today = reads.today();
    let ago = |days: i8| today.checked_sub(Span::new().days(days)).ok();
    let day = |day: Date| reads.days(&day.to_string());
    match text.to_ascii_lowercase().as_str() {
        "today" => day(today),
        "yesterday" => day(ago(1)?),
        "thisweek" => {
            let monday = ago(today.weekday().to_monday_zero_offset())?;
            let sunday = monday.checked_add(Span::new().days(6)).ok()?;
            Some((day(monday)?.0, day(sunday)?.1))
        }
        "thismonth" => reads.days(&format!("{:04}-{:02}", today.year(), today.month())),
        "thisyear" => reads.days(&format!("{:04}", today.year())),
        _ => reads.days(text),
    }
}

/// Makes `range` the part of it that is in `other` too.
fn narrow<T: Ord + Copy>(range: &mut Between<T>, other: Between<T>) {
    range.0 = range.0.max(other.0);
    range.1 = match (range.1, other.1) {
        (Some(one), Some(other)) => Some(one.min(other)),
        (one, other) => one.or(other),
    };
}
