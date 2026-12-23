//! The words of a line of code, told apart in one pass from left to right.
//!
//! What a comment or letters between quotes leave open goes on in the next line. A quote that has
//! to end with its line and does not is a letter like any other: it stands in a pattern, or in the
//! text of a page.

use std::collections::HashSet;
use std::sync::Arc;

use super::languages::{Escapes, Habit, Here, Keys, Place, Quote, Way};
use super::{Language, Pieces, Span, Tone};

/// Reads a text line by line, from its first on.
#[derive(Clone, Debug)]
pub struct Reader {
    language: &'static Language,
    words: Arc<HashSet<&'static str>>,
    inside: Inside,
    /// Between the `<` and the `>` of a tag.
    tag: bool,
    /// `script` or `style`: once its tag ends, what follows is no markup until it is closed.
    raw: Option<&'static str>,
}

/// What the line before left open.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Inside {
    Nothing,
    /// How many comments, one in another.
    Comment(usize),
    /// Letters, and how many `#` follow the quote that ends them.
    Letters(Quote, usize),
    /// Lines of text up to the one that is this word.
    Here(String),
}

/// What is known of the line that is read.
struct Seen {
    /// Where its first letter that is no blank stands.
    first: usize,
    /// The quotes that nothing ends in it, one bit for each.
    open: u32,
    /// Nothing ends a pattern in it.
    no_pattern: bool,
    /// A command within letters goes on past it.
    no_command: bool,
    /// Between the `((` and the `))` of a sum.
    sum: bool,
    /// The word up to which the lines that follow are text.
    here: Option<String>,
    /// Where the next `{`, `;` or `}` stands, and whether it is a `{`, once it was looked for.
    stop: Option<(usize, bool)>,
}

impl Seen {
    /// Whether what follows the word that ends at `at` makes it the name of a property: `:` does,
    /// unless a block begins after it, as after `a:hover`.
    fn is_property(&mut self, line: &str, at: usize) -> bool {
        let Some(value) = line[at..].trim_start().strip_prefix(':') else {
            return false;
        };
        let stop = match self.stop {
            Some(stop) if stop.0 >= at => stop,
            _ => {
                let next = line[at..].find(['{', ';', '}']);
                next.map_or((line.len(), false), |next| {
                    (at + next, line[at + next..].starts_with('{'))
                })
            }
        };
        self.stop = Some(stop);
        !value.starts_with(':') && !stop.1
    }
}

fn is_word(letter: char) -> bool {
    letter == '_' || letter.is_alphanumeric()
}

/// Where the letters that begin at `at` end, past what ends them.
fn closes(line: &str, mut at: usize, quote: Quote, hashes: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    while let Some(rest) = bytes.get(at..).filter(|rest| !rest.is_empty()) {
        if rest[0] == b'\\' && takes_next(quote, rest) {
            at += 2;
            continue;
        }
        if let Some(after) = rest.strip_prefix(quote.close.as_bytes())
            && after.len() >= hashes
            && after[..hashes].iter().all(|it| *it == b'#')
        {
            let twice = matches!(quote.escapes, Escapes::Twice | Escapes::Either);
            if !(twice && after.starts_with(quote.close.as_bytes())) {
                return Some(at + quote.close.len() + hashes);
            }
            at += quote.close.len();
        }
        at += 1;
    }
    None
}

/// Whether the `\` that `rest` begins with takes the letter after it with it.
fn takes_next(quote: Quote, rest: &[u8]) -> bool {
    match (quote.escapes, rest.get(1)) {
        (Escapes::Slash, _) | (Escapes::Either, Some(b'\\')) => true,
        // `'it\'s'`, but not `'c:\', 1`.
        (Escapes::Either, Some(b'\'')) => {
            let next = rest[2..].iter().find(|it| !it.is_ascii_whitespace());
            !matches!(next, None | Some(b',' | b')' | b';'))
        }
        _ => false,
    }
}

/// Where the letters end that begin with the `"` at `at`: a command within them (`$(…)`) has
/// quotes of its own.
fn closes_past_commands(line: &str, at: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    // What is open: each `"` and `(` is within the one before it.
    let mut open = vec![b'"'];
    let mut at = at + 1;
    while let (Some(byte), Some(last)) = (bytes.get(at), open.last()) {
        match (last, byte) {
            (_, b'\\') => at += 1,
            (b'"', b'"') | (b'(', b')') => drop(open.pop()),
            (b'"', b'$') if bytes.get(at + 1) == Some(&b'(') => {
                open.push(b'(');
                at += 1;
            }
            (b'(', b'"' | b'(') => open.push(*byte),
            (b'(', b'\'') => at += 1 + line[at + 1..].find('\'')?,
            _ => {}
        }
        at += 1;
        if open.is_empty() {
            return Some(at);
        }
    }
    None
}

impl Reader {
    pub fn new(language: &'static Language) -> Reader {
        Reader {
            language,
            words: Arc::new(language.words.split_whitespace().collect()),
            inside: Inside::Nothing,
            tag: false,
            raw: None,
        }
    }

    /// The pieces of the next line, which are `line` one after another.
    pub fn line(&mut self, line: &str) -> Vec<Span> {
        let mut pieces = Pieces::new(line);
        match self.language.way {
            Way::Changes => pieces.put(0, line.len(), change(line)),
            Way::Tags => self.tags(line, &mut pieces),
            Way::Words => self.code(line, &mut pieces),
        }
        pieces.all()
    }

    fn code(&mut self, line: &str, pieces: &mut Pieces<'_>) {
        let blanks = line.len() - line.trim_start().len();
        let mut seen = Seen {
            first: blanks,
            open: 0,
            no_pattern: false,
            no_command: false,
            sum: false,
            here: None,
            stop: None,
        };
        let begun = self.inside != Inside::Nothing;
        let mut at = self.go_on(line, pieces);
        if !begun {
            at = self.key(line, blanks, pieces);
        }
        while at < line.len() {
            at = self.next(line, at, &mut seen, pieces);
        }
        if let Some(word) = seen.here
            && self.inside == Inside::Nothing
        {
            self.inside = Inside::Here(word);
        }
    }

    /// Goes on with what the line before left open, and gives where that ends.
    fn go_on(&mut self, line: &str, pieces: &mut Pieces<'_>) -> usize {
        match self.inside.clone() {
            Inside::Nothing => 0,
            Inside::Comment(depth) => self.comment(line, 0, 0, depth, pieces),
            Inside::Letters(quote, hashes) => self.letters(line, 0, 0, (quote, hashes), pieces),
            Inside::Here(word) => {
                let after = line.trim_start().strip_prefix(&word);
                let after = after.filter(|after| match self.language.here {
                    Here::Php => !after.starts_with(is_word),
                    _ => after.trim().is_empty(),
                });
                if after.is_some() {
                    self.inside = Inside::Nothing;
                }
                let end = line.len() - after.map_or(0, str::len);
                pieces.put(0, end, Tone::Letters);
                end
            }
        }
    }

    /// The comment that begins at `from` and is read up to `at`.
    fn comment(
        &mut self,
        line: &str,
        from: usize,
        mut at: usize,
        mut depth: usize,
        pieces: &mut Pieces<'_>,
    ) -> usize {
        let (open, close) = self.language.block.unwrap_or(("", ""));
        self.inside = Inside::Nothing;
        while let Some(rest) = line.as_bytes().get(at..).filter(|rest| !rest.is_empty()) {
            if rest.starts_with(close.as_bytes()) {
                at += close.len().max(1);
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    pieces.put(from, at, Tone::Comment);
                    return at;
                }
            } else if self.language.has(Habit::Nested) && rest.starts_with(open.as_bytes()) {
                at += open.len();
                depth += 1;
            } else {
                at += 1;
            }
        }
        pieces.put(from, line.len(), Tone::Comment);
        self.inside = Inside::Comment(depth);
        line.len()
    }

    /// The letters that begin at `from` and are read up to `at`; they may go on over lines.
    fn letters(
        &mut self,
        line: &str,
        from: usize,
        at: usize,
        (quote, hashes): (Quote, usize),
        pieces: &mut Pieces<'_>,
    ) -> usize {
        let end = closes(line, at, quote, hashes);
        self.inside = match end {
            Some(_) => Inside::Nothing,
            None => Inside::Letters(quote, hashes),
        };
        let end = end.unwrap_or(line.len());
        pieces.put(from, end, Tone::Letters);
        end
    }

    /// The key a line begins with, and the head of a section; where the rest begins.
    fn key(&self, line: &str, blanks: usize, pieces: &mut Pieces<'_>) -> usize {
        let Keys::First(signs) = self.language.keys else {
            return 0;
        };
        let mut from = blanks;
        if signs.contains(&'=') && line[from..].starts_with('[') {
            let end = line.rfind(']').map_or(line.len(), |end| end + 1);
            pieces.put(from, end, Tone::Keyword);
            return end;
        }
        // What `make` runs is no key.
        if self.language.signs.first().is_some_and(|it| it.0 == '$') && line.starts_with('\t') {
            return 0;
        }
        while let Some(rest) = line[from..].strip_prefix("- ") {
            from = line.len() - rest.trim_start().len();
        }
        for (at, letter) in line[from..].char_indices() {
            let after = &line[from + at + letter.len_utf8()..];
            if signs.contains(&letter) {
                let apart = after.is_empty() || after.starts_with(char::is_whitespace);
                if letter != ':' || signs.len() > 1 || apart {
                    pieces.put(from, from + at, Tone::Tag);
                    return line.len() - after.len();
                }
            }
            if matches!(letter, '"' | '\'' | '{' | '#' | ';') {
                break;
            }
        }
        0
    }

    /// The piece at `at`, and where the next one begins.
    fn next(&mut self, line: &str, at: usize, seen: &mut Seen, pieces: &mut Pieces<'_>) -> usize {
        let language = self.language;
        let rest = &line[at..];
        let Some(letter) = rest.chars().next() else {
            return line.len();
        };
        if let Some((open, _)) = language.block
            && rest.starts_with(open)
        {
            return self.comment(line, at, at + open.len(), 1, pieces);
        }
        if language.here == Here::Shell {
            if letter == '\\' {
                // The letter after it is no sign.
                return at + 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
            }
            seen.sum = rest.starts_with("((") || (seen.sum && !rest.starts_with("))"));
        }
        if self.is_comment(line, at, seen) {
            pieces.put(at, line.len(), Tone::Comment);
            return line.len();
        }
        if let Some(end) = self.quoted(line, at, seen, pieces) {
            return end;
        }
        let found = if language.has(Habit::Lifetimes) && letter == '\'' {
            mark(rest).map(|(length, tone)| (at + length, tone))
        } else if letter.is_ascii_digit() {
            Some((at + number(rest), Tone::Number))
        } else if is_word(letter) {
            return self.word(line, at, seen, pieces);
        } else if letter == '/'
            && language.has(Habit::Patterns)
            && !seen.no_pattern
            && begins_pattern(&line[..at])
        {
            let end = pattern(line, at);
            seen.no_pattern = end.is_none();
            end.map(|end| (end, Tone::Letters))
        } else {
            self.sign(rest, letter).map(|(end, tone)| (at + end, tone))
        };
        if letter == '<' && seen.here.is_none() && !seen.sum {
            seen.here = here(language.here, &line[..at], rest);
        }
        if let Some((end, tone)) = found {
            pieces.put(at, end, tone);
            return end;
        }
        at + letter.len_utf8()
    }

    fn is_comment(&self, line: &str, at: usize, seen: &Seen) -> bool {
        let counts = match self.language.place {
            Place::Anywhere => true,
            Place::Apart => at == 0 || line[..at].ends_with(char::is_whitespace),
            Place::First => at <= seen.first,
        };
        // `#[Note]`
        let is_note = self.language.here == Here::Php && line[at..].starts_with("#[");
        counts
            && !is_note
            && self.language.comments.iter().any(|mark| {
                let start = line.get(at..at + mark.len());
                start.is_some_and(|start| start.eq_ignore_ascii_case(mark))
            })
    }

    /// Letters between quotes, when they begin at `at`.
    fn quoted(
        &mut self,
        line: &str,
        at: usize,
        seen: &mut Seen,
        pieces: &mut Pieces<'_>,
    ) -> Option<usize> {
        let language = self.language;
        // `key: don't`
        if language.keys != Keys::No && line[..at].ends_with(is_word) {
            return None;
        }
        if language.here == Here::Shell && line[at..].starts_with('"') && !seen.no_command {
            if let Some(end) = closes_past_commands(line, at) {
                pieces.put(at, end, Tone::Letters);
                return Some(end);
            }
            seen.no_command = true;
        }
        for (index, quote) in language.quotes.iter().enumerate() {
            let bit = 1 << index;
            if seen.open & bit != 0 || !line[at..].starts_with(quote.open) {
                continue;
            }
            let from = at + quote.open.len();
            if quote.lines {
                return Some(self.letters(line, at, from, (*quote, 0), pieces));
            }
            if let Some(end) = closes(line, from, *quote, 0) {
                let is_key = language.keys != Keys::No && line[end..].trim_start().starts_with(':');
                let tone = if is_key { Tone::Tag } else { Tone::Letters };
                pieces.put(at, end, tone);
                return Some(end);
            }
            seen.open |= bit;
        }
        None
    }

    fn word(&mut self, line: &str, at: usize, seen: &mut Seen, pieces: &mut Pieces<'_>) -> usize {
        let language = self.language;
        let sheet = language.keys == Keys::Colon;
        let goes = |letter: char| is_word(letter) || (sheet && letter == '-');
        let end = line[at..]
            .find(|letter| !goes(letter))
            .map_or(line.len(), |length| at + length);
        let word = &line[at..end];
        if language.has(Habit::Lifetimes) && matches!(word, "r" | "br" | "cr") {
            let hashes = line[end..].bytes().take_while(|it| *it == b'#').count();
            if line[end + hashes..].starts_with('"') {
                let raw = Quote {
                    open: "\"",
                    close: "\"",
                    escapes: Escapes::No,
                    lines: true,
                };
                return self.letters(line, at, end + hashes + 1, (raw, hashes), pieces);
            }
        }
        // `it.type` is a name, but `it.await` is not.
        let named = line[..at].ends_with('.') && word != "await";
        let known = !named
            && word.len() < 40
            && if language.has(Habit::Caseless) {
                self.words.contains(word.to_lowercase().as_str())
            } else {
                self.words.contains(word)
            };
        if known {
            pieces.put(at, end, Tone::Keyword);
        } else if sheet && seen.is_property(line, end) {
            pieces.put(at, end, Tone::Tag);
        }
        end
    }

    /// A word with a sign before it that says what it is: how long it is.
    fn sign(&self, rest: &str, letter: char) -> Option<(usize, Tone)> {
        let (_, tone) = self
            .language
            .signs
            .iter()
            .find(|(sign, _)| *sign == letter)?;
        let after = &rest[letter.len_utf8()..];
        let name = if letter == '$' {
            after.strip_prefix('{').unwrap_or(after)
        } else {
            after
        };
        let length = name.find(|letter| !is_word(letter)).unwrap_or(name.len());
        (length > 0).then_some((rest.len() - name.len() + length, *tone))
    }

    /// A line of a text with tags in it.
    fn tags(&mut self, line: &str, pieces: &mut Pieces<'_>) {
        let mut at = self.go_on(line, pieces);
        while at < line.len() {
            at = if self.tag {
                self.in_tag(line, at, pieces)
            } else {
                self.between_tags(line, at, pieces)
            };
        }
    }

    fn in_tag(&mut self, line: &str, at: usize, pieces: &mut Pieces<'_>) -> usize {
        let rest = &line[at..];
        let mut quotes = self.language.quotes.iter();
        if let Some(quote) = quotes.find(|quote| rest.starts_with(quote.open)) {
            return self.letters(line, at, at + quote.open.len(), (*quote, 0), pieces);
        }
        if rest.starts_with('>') {
            self.tag = false;
            if line[..at].ends_with('/') {
                self.raw = None;
            }
            pieces.put(at, at + 1, Tone::Tag);
            return at + 1;
        }
        let ends =
            |letter: char| matches!(letter, '>' | '"' | '\'' | '=') || letter.is_whitespace();
        let length = rest.find(ends).unwrap_or(rest.len());
        if length == 0 {
            return at + rest.chars().next().map_or(1, char::len_utf8);
        }
        let tone = if line[..at].ends_with('=') {
            Tone::Letters
        } else if matches!(&rest[..length], "/" | "?") {
            Tone::Tag
        } else {
            Tone::Keyword
        };
        pieces.put(at, at + length, tone);
        at + length
    }

    fn between_tags(&mut self, line: &str, mut at: usize, pieces: &mut Pieces<'_>) -> usize {
        if let Some(name) = self.raw {
            let mut ends = line[at..].match_indices("</").map(|(end, _)| at + end);
            let Some(end) = ends.find(|end| {
                let named = line.get(end + 2..end + 2 + name.len());
                named.is_some_and(|it| it.eq_ignore_ascii_case(name))
            }) else {
                return line.len();
            };
            self.raw = None;
            at = end;
        }
        let Some(next) = line[at..].find(['<', '&']) else {
            return line.len();
        };
        at += next;
        let rest = &line[at..];
        if let Some((open, _)) = self.language.block
            && rest.starts_with(open)
        {
            return self.comment(line, at, at + open.len(), 1, pieces);
        }
        let data = Quote {
            open: "<![CDATA[",
            close: "]]>",
            escapes: Escapes::No,
            lines: true,
        };
        if rest.starts_with(data.open) {
            return self.letters(line, at, at + data.open.len(), (data, 0), pieces);
        }
        if let Some(name) = rest.strip_prefix('&') {
            let ends = |letter: char| !letter.is_ascii_alphanumeric() && letter != '#';
            let end = name.find(ends);
            let end = end.filter(|end| (1..12).contains(end) && name[*end..].starts_with(';'));
            return end.map_or(at + 1, |end| {
                pieces.put(at, at + end + 2, Tone::Number);
                at + end + 2
            });
        }
        let begins = |letter: char| letter.is_alphabetic() || matches!(letter, '/' | '!' | '?');
        if !rest[1..].starts_with(begins) {
            return at + 1;
        }
        let ends = |letter: char| letter.is_whitespace() || matches!(letter, '>' | '/');
        let start = if rest.starts_with("</") { 2 } else { 1 };
        let end = rest[start..]
            .find(ends)
            .map_or(rest.len(), |end| start + end);
        let name = &rest[1..end];
        let mut raws = ["script", "style"].into_iter();
        self.raw = raws.find(|raw| name.eq_ignore_ascii_case(raw));
        self.tag = true;
        pieces.put(at, at + end, Tone::Tag);
        at + end
    }
}

/// What a line of a list of changes is.
fn change(line: &str) -> Tone {
    let heads = ["diff ", "index ", "--- ", "+++ ", "Only in "];
    if heads.iter().any(|head| line.starts_with(head)) {
        Tone::Comment
    } else if line.starts_with("@@") {
        Tone::Number
    } else if line.starts_with(['+', '>']) {
        Tone::Letters
    } else if line.starts_with(['-', '<']) {
        Tone::Keyword
    } else {
        Tone::Plain
    }
}

/// A letter between quotes or a lifetime, as Rust writes them: how long it is.
fn mark(rest: &str) -> Option<(usize, Tone)> {
    let after = &rest[1..];
    let first = after.chars().next()?;
    if first == '\\' {
        // `'\u{10ffff}'` is the longest.
        let end = after.char_indices().skip(2).take(12);
        let end = end.into_iter().find(|(_, letter)| *letter == '\'')?.0;
        return Some((end + 2, Tone::Letters));
    }
    if after[first.len_utf8()..].starts_with('\'') {
        return Some((first.len_utf8() + 2, Tone::Letters));
    }
    let length = after.find(|letter| !is_word(letter)).unwrap_or(after.len());
    (length > 0).then_some((length + 1, Tone::Tag))
}

/// How long the number is that `rest` begins with.
fn number(rest: &str) -> usize {
    let bytes = rest.as_bytes();
    let plain = !rest.starts_with("0x") && !rest.starts_with("0X");
    let mut end = 1;
    while let Some(&byte) = bytes.get(end) {
        let digit = bytes.get(end + 1).is_some_and(u8::is_ascii_digit);
        let goes = match byte {
            b'.' | b'\'' => digit,
            b'+' | b'-' => digit && plain && matches!(bytes[end - 1], b'e' | b'E'),
            _ => byte == b'_' || byte.is_ascii_alphanumeric(),
        };
        if !goes {
            break;
        }
        end += 1;
    }
    end
}

/// Whether a `/` after `before` begins a pattern: not after a value, and not in `</p>`.
fn begins_pattern(before: &str) -> bool {
    const WORDS: [&str; 14] = [
        "await",
        "case",
        "delete",
        "do",
        "else",
        "in",
        "instanceof",
        "new",
        "of",
        "return",
        "throw",
        "typeof",
        "void",
        "yield",
    ];
    if before.ends_with('<') {
        return false;
    }
    let before = before.trim_end();
    let word = before.trim_end_matches(is_word).len();
    if word < before.len() {
        return WORDS.contains(&&before[word..]);
    }
    !before.ends_with([')', ']', '}', '"', '\'', '`'])
}

/// Where the pattern ends that begins at `at`.
fn pattern(line: &str, at: usize) -> Option<usize> {
    let mut among = false;
    let mut letters = line[at + 1..].char_indices();
    while let Some((end, letter)) = letters.next() {
        match letter {
            '\\' => drop(letters.next()),
            '[' => among = true,
            ']' => among = false,
            '/' if !among => {
                let after = at + 1 + end + 1;
                let flags = line[after..].find(|it: char| !it.is_ascii_lowercase());
                return Some(flags.map_or(line.len(), |flags| after + flags));
            }
            _ => {}
        }
    }
    None
}

/// The word up to which the lines after this one are text, when the `<<` that `rest` begins with
/// says so; `before` is what the line has before it.
fn here(way: Here, before: &str, rest: &str) -> Option<String> {
    let sign = match way {
        Here::No => return None,
        Here::Shell | Here::Script => "<<",
        Here::Php => "<<<",
    };
    let after = rest.strip_prefix(sign)?;
    // `<<<` gives a shell a text of one line.
    if before.ends_with('<') || after.starts_with('<') {
        return None;
    }
    let marked = after.starts_with(['-', '~']);
    let mut after = after.strip_prefix(['-', '~']).unwrap_or(after);
    if way != Here::Script {
        after = after.trim_start();
    }
    let quote = after.chars().next().filter(|it| matches!(it, '"' | '\''));
    let word = if let Some(quote) = quote {
        after[1..].split_once(quote)?.0
    } else {
        let after = after.strip_prefix('\\').unwrap_or(after);
        let ends = |it: char| {
            let shell = way == Here::Shell && !it.is_whitespace() && !";|&<>()$`\"'".contains(it);
            !is_word(it) && !shell
        };
        after.split(ends).next().unwrap_or_default()
    };
    let is_name = quote.is_some() || !word.starts_with(|it: char| it.is_ascii_digit());
    let counts = match way {
        // Numbers are moved by it too.
        Here::Shell => !before.ends_with(|it: char| it.is_ascii_digit()),
        Here::Script if !marked => {
            let large = quote.is_some() || !word.contains(char::is_lowercase);
            large && !before.ends_with(|it| is_word(it) || matches!(it, ')' | ']'))
        }
        _ => true,
    };
    (counts && is_name && !word.is_empty()).then(|| word.to_owned())
}
