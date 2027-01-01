//! Reading formats.

use super::{Format, How, Kind, Only, Section};

/// The most sections: for what is above nothing, below, nothing itself, and texts.
const SECTIONS: usize = 4;
/// The most bytes of one: programs take 255 letters.
const LONGEST: usize = 1024;

/// A part of a format.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Token {
    /// What is written as it stands there.
    Text(String),
    /// The number as it is: `General`.
    Whole,
    /// The same, or a text as it is: `@`.
    Typed,
    /// A digit: `0` is always there, `?` leaves its room, `#` is there when there is one.
    Digit(char),
    Point,
    /// Between digits it asks for groups of three, after them for thousands of them.
    Comma,
    Percent,
    /// `E+` or `E-`, and whether what is above nothing gets its sign.
    Power(bool),
    /// A part of a date, `y`, `m`, `d`, `h`, `n` (a minute) or `s`, `a` (a day of the week in
    /// Korean), and how often it is written.
    Date(char, usize),
    /// Hours, minutes or seconds in all: `[h]`.
    All(char, usize),
    /// The digits of a part of a second.
    Part(usize),
    /// `AM/PM` or `A/P`.
    Half(bool),
}

pub(super) fn format(code: &str) -> Format {
    if code.is_empty() || code.len() > LONGEST {
        return Format::default();
    }
    let mut reading = Reading {
        letters: code.chars().collect(),
        at: 0,
    };
    let mut sections = Vec::new();
    // A sign between two is there even when nothing is behind it: `0;` shows nothing below nothing.
    while sections.len() < SECTIONS && reading.at <= reading.letters.len() {
        sections.push(reading.section());
    }
    // The last of four is for texts, which are not changed, and so is one of fewer that says so.
    let hides_texts = sections.len() == SECTIONS && sections[SECTIONS - 1].tokens.is_empty();
    sections.truncate(SECTIONS - 1);
    let is_for_texts = |section: &Section| section.tokens.contains(&Token::Typed);
    if sections.len() > 1 && sections.last().is_some_and(is_for_texts) {
        sections.pop();
    }
    Format {
        sections,
        hides_texts,
    }
}

struct Reading {
    letters: Vec<char>,
    at: usize,
}

impl Reading {
    fn next(&mut self) -> Option<char> {
        let letter = self.letters.get(self.at).copied();
        self.at += 1;
        letter
    }

    /// Whether `word` comes next, in small or large letters. It is read then.
    fn is_next(&mut self, word: &str) -> bool {
        let rest = &self.letters[self.at.min(self.letters.len())..];
        let mut count = 0;
        let same = word.chars().all(|letter| {
            count += 1;
            rest.get(count - 1)
                .is_some_and(|other| other.eq_ignore_ascii_case(&letter))
        });
        if same {
            self.at += count;
        }
        same
    }

    /// How often `letter`, which was just read, stands there, one after the other.
    fn count(&mut self, letter: char) -> usize {
        let mut count = 1;
        while self
            .letters
            .get(self.at)
            .is_some_and(|next| next.eq_ignore_ascii_case(&letter))
        {
            self.at += 1;
            count += 1;
        }
        count
    }

    /// Reads up to the end of a section.
    fn section(&mut self) -> Section {
        let mut section = Section {
            only: None,
            kind: Kind::Plain,
            tokens: Vec::new(),
            is_korean: false,
        };
        let mut is_known = true;
        loop {
            if self.is_next("General") {
                section.tokens.push(Token::Whole);
                continue;
            }
            for (word, is_long) in [("AM/PM", true), ("A/P", false)] {
                if self.is_next(word) {
                    section.tokens.push(Token::Half(is_long));
                }
            }
            let Some(letter) = self.next() else {
                break;
            };
            let token = match letter {
                ';' => break,
                '"' => {
                    let begin = self.at;
                    while self.next().is_some_and(|letter| letter != '"') {}
                    let end = (self.at - 1).min(self.letters.len());
                    Token::Text(self.letters[begin..end].iter().collect())
                }
                '\\' => Token::Text(self.next().into_iter().collect()),
                // Room as wide as the next letter, and one that fills the cell.
                '_' => {
                    self.next();
                    Token::Text(" ".to_owned())
                }
                '*' => {
                    self.next();
                    continue;
                }
                '[' => match self.bracket(&mut section) {
                    Some(token) => token,
                    None => continue,
                },
                '0' | '#' | '?' => Token::Digit(letter),
                '.' => Token::Point,
                ',' => Token::Comma,
                '%' => Token::Percent,
                '@' => Token::Typed,
                'E' | 'e' if matches!(self.letters.get(self.at), Some('+' | '-')) => {
                    Token::Power(self.next() == Some('+'))
                }
                // A fraction, `# ?/?`, when digits stand before it. It is seen to below.
                '/' => Token::Text("/".to_owned()),
                letter => match letter.to_ascii_lowercase() {
                    letter @ ('y' | 'm' | 'd' | 'h' | 's' | 'a') => {
                        Token::Date(letter, self.count(letter))
                    }
                    // The year, as Japan and Korea write it.
                    'e' => {
                        self.count('e');
                        Token::Date('y', 4)
                    }
                    'g' | 'b' => {
                        is_known = false;
                        continue;
                    }
                    _ => Token::Text(letter.to_string()),
                },
            };
            section.tokens.push(token);
        }
        settle(&mut section, is_known);
        section
    }

    /// What stands in brackets: a colour, a condition, the sign of a currency, or a part of a time.
    fn bracket(&mut self, section: &mut Section) -> Option<Token> {
        let begin = self.at;
        while self.next().is_some_and(|letter| letter != ']') {}
        let end = (self.at - 1).min(self.letters.len());
        let inner: String = self.letters[begin..end].iter().collect();
        if let Some(currency) = inner.strip_prefix('$') {
            let (sign, country) = currency.split_once('-').unwrap_or((currency, ""));
            // The last three digits are the language.
            section.is_korean |= country.ends_with("412") || country.eq_ignore_ascii_case("ko-KR");
            return (!sign.is_empty()).then(|| Token::Text(sign.to_owned()));
        }
        let first = inner.chars().next()?.to_ascii_lowercase();
        if matches!(first, 'h' | 'm' | 's')
            && inner
                .chars()
                .all(|letter| letter.eq_ignore_ascii_case(&first))
        {
            return Some(Token::All(first, inner.len()));
        }
        for (sign, how) in [
            ("<=", How::LessOrSame),
            (">=", How::MoreOrSame),
            ("<>", How::Other),
            ("<", How::Less),
            (">", How::More),
            ("=", How::Same),
        ] {
            if let Some(than) = inner.strip_prefix(sign) {
                section.only = than.trim().parse().ok().map(|than| Only { how, than });
                break;
            }
        }
        None
    }
}

/// Tells what `section` is, of its parts, and what those are that depend on others.
fn settle(section: &mut Section, is_known: bool) {
    let tokens = &mut section.tokens;
    let is_date =
        |token: &Token| matches!(token, Token::Date(..) | Token::All(..) | Token::Half(_));
    let is_digit = |token: &Token| matches!(token, Token::Digit(_));
    if tokens.iter().any(is_date) {
        section.kind = Kind::Date;
        parts_of_seconds(tokens);
        minutes(tokens);
    } else if tokens.iter().any(is_digit) {
        section.kind = Kind::Number;
        let slash = Token::Text("/".to_owned());
        let slash = tokens.iter().position(|token| *token == slash);
        if slash.is_some_and(|at| tokens[..at].iter().any(is_digit)) {
            section.kind = Kind::Unknown;
        }
    }
    if !is_known {
        section.kind = Kind::Unknown;
    }
}

/// `ss.00`: the zeros after the point are digits of a part of a second.
fn parts_of_seconds(tokens: &mut Vec<Token>) {
    let mut at = 0;
    while at < tokens.len() {
        let zeros = tokens[at + 1..].iter();
        let zeros = zeros
            .take_while(|token| **token == Token::Digit('0'))
            .count();
        if tokens[at] == Token::Point && zeros > 0 {
            tokens.splice(at..=at + zeros, [Token::Part(zeros.min(3))]);
        }
        at += 1;
    }
    for token in tokens {
        match token {
            Token::Point => *token = Token::Text(".".to_owned()),
            Token::Comma => *token = Token::Text(",".to_owned()),
            Token::Digit(digit) => *token = Token::Text(digit.to_string()),
            Token::Percent => *token = Token::Text("%".to_owned()),
            _ => {}
        }
    }
}

/// `m` is a month, but beside an hour or a second it is a minute.
fn minutes(tokens: &mut [Token]) {
    let times: Vec<usize> = (0..tokens.len())
        .filter(|at| matches!(tokens[*at], Token::Date(..) | Token::All(..)))
        .collect();
    let is = |token: &Token, wanted: char| match token {
        Token::Date(letter, _) | Token::All(letter, _) => *letter == wanted,
        _ => false,
    };
    for (index, at) in times.iter().enumerate() {
        let Token::Date('m', count @ 1..=2) = tokens[*at] else {
            continue;
        };
        let after_hour = index > 0 && is(&tokens[times[index - 1]], 'h');
        let before_second = times
            .get(index + 1)
            .is_some_and(|next| is(&tokens[*next], 's'));
        if after_hour || before_second {
            tokens[*at] = Token::Date('n', count);
        }
    }
}
