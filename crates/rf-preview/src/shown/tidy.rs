//! Data that a program wrote without line breaks, set in lines. Only blanks change: numbers keep
//! their digits, and what is broken stays so.

/// A text with a line longer than this was not written to be read.
const LONG: usize = 200;
/// The deepest place that is still set further in.
const DEEPEST: usize = 40;
/// The most lines that are made; the rest follows in one.
const MOST_LINES: usize = 20_000;
/// A list no longer than this stays in one line, when it holds no other.
const SHORT: usize = 80;

/// The lines that are made.
struct Set {
    text: String,
    lines: usize,
    depth: usize,
}

impl Set {
    fn new(text: &str) -> Option<Set> {
        text.lines().any(is_long).then(|| Set {
            text: String::with_capacity(text.len() * 2),
            lines: 0,
            depth: 0,
        })
    }

    /// Begins a line, unless the last one is empty still.
    fn line(&mut self) {
        let end = self.text.trim_end_matches(' ').len();
        let is_empty = self.text[..end].ends_with('\n');
        if is_empty || (self.lines < MOST_LINES && end > 0) {
            self.text.truncate(end);
            if !is_empty {
                self.lines += 1;
                self.text.push('\n');
            }
            for _ in 0..self.depth.min(DEEPEST) {
                self.text.push_str("  ");
            }
        }
    }

    fn deeper(&mut self) {
        self.depth += 1;
    }

    fn back(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
}

fn is_long(text: &str) -> bool {
    text.len() > LONG && text.chars().nth(LONG).is_some()
}

/// Where the letters that `text` begins with, a quote, end.
fn quoted(text: &str) -> usize {
    let mut letters = text.char_indices().skip(1);
    while let Some((at, letter)) = letters.next() {
        match letter {
            '\\' => drop(letters.next()),
            '"' => return at + 1,
            _ => {}
        }
    }
    text.len()
}

/// JSON in lines; none when it has lines already.
pub(super) fn json(text: &str) -> Option<String> {
    let mut set = Set::new(text)?;
    let mut rest = text.trim_start();
    // Whether blanks were before it.
    let mut apart = false;
    while let Some(letter) = rest.chars().next() {
        let note = note(rest);
        let length = note.unwrap_or_else(|| match letter {
            '"' => quoted(rest),
            '{' | '[' => short(rest).unwrap_or(1),
            _ => letter.len_utf8(),
        });
        let (piece, after) = rest.split_at(length);
        rest = after.trim_start();
        // One value after another: each line of such a file is one.
        let begins = !matches!(piece, "}" | "]" | "," | ":") && !set.text.ends_with(": ");
        let closed = set.text.ends_with(['}', ']', '"']) || matches!(letter, '{' | '[' | '"');
        if set.depth == 0 && begins && (apart || closed) {
            set.line();
        }
        apart = rest.len() < after.len();
        match piece {
            _ if note.is_some() => {
                set.text.push_str(piece.trim_end());
                // What follows would be part of it.
                if set.lines >= MOST_LINES {
                    set.text.push('\n');
                }
                set.line();
            }
            "{" | "[" => {
                set.text.push_str(piece);
                set.deeper();
                set.line();
            }
            "}" | "]" => {
                set.back();
                set.line();
                set.text.push_str(piece);
            }
            "," => {
                set.text.push(',');
                set.line();
            }
            ":" => set.text.push_str(": "),
            _ => {
                set.text.push_str(piece);
                // `1 2`: the blank between two words is part of them.
                let word = |it: char| it.is_alphanumeric();
                if apart && letter != '"' && rest.starts_with(word) {
                    set.text.push(' ');
                }
            }
        }
    }
    Some(set.text)
}

/// How long the note is that `text` begins with: some write them although JSON has none.
fn note(text: &str) -> Option<usize> {
    let end = match text.get(..2)? {
        "//" => text.find('\n'),
        "/*" => text[2..].find("*/").map(|at| at + 4),
        _ => return None,
    };
    Some(end.unwrap_or(text.len()))
}

/// How long the list is that `text` begins with, when it is short and holds no other.
fn short(text: &str) -> Option<usize> {
    let mut at = 1;
    while at < SHORT {
        match text.as_bytes().get(at)? {
            b'"' => at += quoted_within(&text[at..])?,
            b'{' | b'[' | b'\n' => return None,
            b'}' | b']' => return Some(at + 1),
            _ => at += 1,
        }
        // Not within a letter.
        while !text.is_char_boundary(at) {
            at += 1;
        }
    }
    None
}

fn quoted_within(text: &str) -> Option<usize> {
    let end = text.char_indices().nth(SHORT).map_or(text.len(), |it| it.0);
    let length = quoted(&text[..end]);
    text[..length].ends_with('"').then_some(length)
}

/// XML in lines; none when it has lines already.
pub(super) fn xml(text: &str) -> Option<String> {
    let mut set = Set::new(text)?;
    let mut rest = text.trim_start();
    // What was last: a tag that began something, so that what follows may stay beside it.
    let mut begun = false;
    let mut beside = false;
    while !rest.is_empty() {
        let length = piece(rest);
        let (piece, after) = rest.split_at(length);
        if piece.starts_with("</") {
            set.back();
            if !begun && !beside {
                set.line();
            }
            (begun, beside) = (false, false);
            set.text.push_str(piece);
        } else if piece.starts_with('<') {
            set.line();
            set.text.push_str(piece);
            begun = !piece.starts_with("<!") && !piece.starts_with("<?") && !piece.ends_with("/>");
            beside = false;
            if begun {
                set.deeper();
            }
        } else if !piece.trim().is_empty() {
            // A value stays between its tags.
            beside = begun && after.starts_with("</") && !is_long(piece);
            if beside {
                set.text.push_str(piece);
            } else {
                set.line();
                set.text.push_str(piece.trim());
            }
            begun = false;
        }
        rest = after;
    }
    Some(set.text)
}

/// How long the piece is that `text` begins with: a tag, a comment, or what is between them.
fn piece(text: &str) -> usize {
    for (open, close) in [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")] {
        if text.starts_with(open) {
            return text.find(close).map_or(text.len(), |at| at + close.len());
        }
    }
    if !text.starts_with('<') {
        return text.find('<').unwrap_or(text.len());
    }
    let mut quote = None;
    for (at, letter) in text.char_indices() {
        match (quote, letter) {
            (None, '>') => return at + 1,
            (None, '"' | '\'') => quote = Some(letter),
            (Some(open), _) if open == letter => quote = None,
            _ => {}
        }
    }
    text.len()
}
