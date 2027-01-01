//! Looking for one word: in a name, as the whole of one, or in a path.

use memchr::memmem::Finder;

/// How well a word matches a name, the less the better: it is the name, with or without an extension.
const SAME: u8 = 0;
/// The name begins with it.
const BEGINS: u8 = 1;
/// A word of the name begins with it.
const BEGINS_WORD: u8 = 2;
/// It is somewhere in the name, or what matches is no single word.
pub(crate) const SOMEWHERE: u8 = 3;

/// How well `word` matches the folded name `name`; `None` when it is not in it.
pub(crate) fn rank(name: &[u8], word: &Finder<'_>) -> Option<u8> {
    let needle = word.needle();
    if let Some(rest) = name.strip_prefix(needle) {
        let is_extension = |rest: &[u8]| rest.first() == Some(&b'.') && !rest[1..].contains(&b'.');
        return Some(if rest.is_empty() || is_extension(rest) {
            SAME
        } else {
            BEGINS
        });
    }
    let mut from = word.find(name)?;
    loop {
        if begins_word(name, from) {
            return Some(BEGINS_WORD);
        }
        // The next one may overlap this one.
        let Some(next) = word.find(&name[from + 1..]) else {
            return Some(SOMEWHERE);
        };
        from += 1 + next;
    }
}

/// Whether what begins at `at` in `name` begins a word: the letter before it is none of a word.
fn begins_word(name: &[u8], at: usize) -> bool {
    let before = &name[..at];
    let Some(last) = before.last() else {
        return true;
    };
    if last.is_ascii() {
        return !last.is_ascii_alphanumeric();
    }
    let start = before.len()
        - before
            .iter()
            .rev()
            .take_while(|byte| is_inside(**byte))
            .count();
    std::str::from_utf8(&before[start.saturating_sub(1)..])
        .ok()
        .and_then(|letter| letter.chars().next())
        .is_none_or(|letter| !letter.is_alphanumeric())
}

/// Whether a byte of UTF-8 goes on with the letter before it.
fn is_inside(byte: u8) -> bool {
    byte & 0xc0 == 0x80
}

/// A pattern that is the whole of a name: the texts between its `*`, with a `?` for any one letter.
#[derive(Debug)]
pub(crate) struct Like(Vec<String>);

impl Like {
    pub(crate) fn new(parts: &[String]) -> Like {
        Like(parts.to_vec())
    }

    pub(crate) fn fits(&self, name: &[u8]) -> bool {
        let (first, last, between) = match self.0.as_slice() {
            [] => return false,
            [all] => return begins(name, all.as_bytes()).is_some_and(<[u8]>::is_empty),
            [first, between @ .., last] => (first, last, between),
        };
        let Some(mut rest) = begins(name, first.as_bytes()) else {
            return false;
        };
        for part in between {
            // The first place where it fits leaves the most for those behind it.
            match letters(rest).find_map(|rest| begins(rest, part.as_bytes())) {
                Some(behind) => rest = behind,
                None => return false,
            }
        }
        let length = last.chars().count();
        let end = rest
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, byte)| !is_inside(**byte))
            .map(|(at, _)| at);
        let start = std::iter::once(rest.len()).chain(end).nth(length);
        start.is_some_and(|start| begins(&rest[start..], last.as_bytes()).is_some())
    }
}

/// What is left of `name` from each of its letters on, and nothing of it at the end.
fn letters(name: &[u8]) -> impl Iterator<Item = &[u8]> {
    (0..=name.len())
        .filter(|at| name.get(*at).is_none_or(|byte| !is_inside(*byte)))
        .map(|at| &name[at..])
}

/// What is behind `text` in a name that begins with it, a `?` of it being any one letter.
fn begins<'a>(name: &'a [u8], text: &[u8]) -> Option<&'a [u8]> {
    let mut rest = name;
    for &byte in text {
        let (first, behind) = rest.split_first()?;
        if byte == b'?' {
            let inside = behind.iter().take_while(|byte| is_inside(**byte)).count();
            rest = &behind[inside..];
        } else if *first == byte {
            rest = behind;
        } else {
            return None;
        }
    }
    Some(rest)
}

/// A word that is looked for in the names of a path ([`crate::Part::InPath`]), cut at each `/`.
#[derive(Debug)]
pub(crate) struct PathWord(Vec<Piece>);

#[derive(Debug)]
enum Piece {
    /// The only one: somewhere in a name.
    In(Box<Finder<'static>>),
    /// The first one ends the name of a folder.
    Ends(String),
    Whole(String),
    /// The last one begins a name.
    Begins(String),
    /// One with a `*` or a `?` is a whole name wherever it is.
    Like(Like),
}

impl PathWord {
    pub(crate) fn new(word: &str) -> PathWord {
        let parts: Vec<&str> = word.split('/').collect();
        let last = parts.len() - 1;
        let pieces = parts.iter().enumerate().filter_map(|(at, part)| {
            let text = (*part).to_owned();
            Some(if part.contains(['*', '?']) {
                let parts: Vec<String> = part.split('*').map(str::to_owned).collect();
                Piece::Like(Like::new(&parts))
            } else if last == 0 {
                Piece::In(Box::new(Finder::new(part).into_owned()))
            } else if at == 0 {
                Piece::Ends(text)
            } else if at == last {
                Piece::Begins(text)
            } else if part.is_empty() {
                // `a//b` is written for `a/b`.
                return None;
            } else {
                Piece::Whole(text)
            })
        });
        PathWord(pieces.collect())
    }

    /// What is looked for somewhere in a name, if that is all there is to it.
    pub(crate) fn in_name(&self) -> Option<&Finder<'static>> {
        match self.0.as_slice() {
            [Piece::In(word)] => Some(word),
            _ => None,
        }
    }

    /// Whether the word ends in `name`, and what is before its last `/` in the names of `above`, from the
    /// nearest folder on.
    pub(crate) fn ends_in<'a>(
        &self,
        name: &[u8],
        mut above: impl Iterator<Item = &'a [u8]>,
    ) -> bool {
        let Some((last, before)) = self.0.split_last() else {
            return false;
        };
        last.fits(name)
            && before
                .iter()
                .rev()
                .all(|piece| above.next().is_some_and(|name| piece.fits(name)))
    }
}

impl Piece {
    fn fits(&self, name: &[u8]) -> bool {
        match self {
            Piece::In(word) => word.find(name).is_some(),
            Piece::Ends(text) => name.ends_with(text.as_bytes()),
            Piece::Whole(text) => name == text.as_bytes(),
            Piece::Begins(text) => name.starts_with(text.as_bytes()),
            Piece::Like(like) => like.fits(name),
        }
    }
}
