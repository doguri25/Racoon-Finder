//! What goes out, line by line, for the list that shows it before it goes (`ui/ai-parts.slint`).
//!
//! A text of 150,000 letters in one piece would be higher than the software renderer can draw, and would be
//! laid out as a whole on the window's thread. So a worker splits it here once, into lines of one height, and
//! the list asks only for those that are in sight. Nothing is left out on the way but the ends of the lines:
//! what is shown is what is sent.

use std::ops::Range;
use std::sync::Arc;

use rf_ai::{Block, Outgoing};

use crate::words::{self, text_cells};

/// How many blanks a tab is drawn as.
const TAB: &str = "    ";

/// A line of what goes out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Its bytes in [`Outgoing::shown`], without the end of the line.
    pub at: Range<usize>,
    /// The block that it is of, by its place in [`Outgoing::blocks`].
    pub block: usize,
}

/// The lines of `out`, each at most `wide` cells wide, where a letter of Hangul takes two. A longer one goes
/// on in the next row, behind a blank where there is one. Takes a while: a worker's.
pub fn rows(out: &Outgoing, wide: usize) -> Vec<Row> {
    split(out.shown(), out.blocks(), wide)
}

fn split(shown: &str, blocks: &[Block], wide: usize) -> Vec<Row> {
    let mut rows = Vec::new();
    let (mut from, mut block) = (0, 0);
    for line in shown.split('\n') {
        while blocks
            .get(block + 1)
            .is_some_and(|next| next.at.start <= from)
        {
            block += 1;
        }
        let end = from + line.len();
        let mut at = from;
        loop {
            let length = fitting(&shown[at..end], wide);
            rows.push(Row {
                at: at..at + length,
                block,
            });
            at += length;
            if at == end {
                break;
            }
        }
        from = end + 1;
    }
    rows
}

/// How many bytes of `line` fit into `wide` cells: up to behind the last blank in the second half of them, or
/// else as many letters as there is room for, and one at least.
fn fitting(line: &str, wide: usize) -> usize {
    let (mut used, mut blank) = (0, None);
    for (at, letter) in line.char_indices() {
        let cells = cells(letter);
        if used + cells > wide && at > 0 {
            return blank.unwrap_or(at);
        }
        used += cells;
        if letter.is_whitespace() && used > wide / 2 {
            blank = Some(at + letter.len_utf8());
        }
    }
    line.len()
}

/// A picture takes as much room as a letter of Hangul, and a tab that of the blanks it is drawn as.
fn cells(letter: char) -> usize {
    match letter {
        '\t' => TAB.len(),
        '\u{1F000}'.. => 2,
        _ => text_cells(letter.encode_utf8(&mut [0; 4])),
    }
}

/// What goes out as the list shows it: every line of it, or with several files one line for each, which is
/// unfolded by a press. It has its own copy of the text, so that what was shown can be given away to be sent.
/// A worker makes it, and the window keeps it.
#[derive(Clone)]
pub struct Sent {
    shown: Arc<str>,
    rows: Arc<[Row]>,
    files: Vec<File>,
}

/// A block, and which of the rows are its own.
#[derive(Clone)]
struct File {
    /// `None`: the sentence, which has no line above it.
    name: Option<String>,
    letters: usize,
    rows: Range<usize>,
    is_open: bool,
}

/// A line of the list.
#[derive(Clone, PartialEq, Eq)]
pub enum Line {
    /// The one above what goes out of a file, which opens and folds it.
    File {
        name: String,
        /// How many letters of its text go.
        letters: String,
        is_open: bool,
        block: usize,
    },
    Text(String),
}

impl std::fmt::Debug for Sent {
    /// Nothing of what is in it: that is of the person's files.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sent").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Line").finish_non_exhaustive()
    }
}

impl Sent {
    /// What `out` shows in rows of `wide` cells. Takes a while: a worker's.
    pub fn new(out: &Outgoing, wide: usize) -> Sent {
        let rows = rows(out, wide);
        // One file is open as it is the only thing to see.
        let is_open = out.blocks().iter().filter(|it| it.name.is_some()).count() < 2;
        let mut from = 0;
        let files = out.blocks().iter().enumerate().map(|(at, block)| {
            let count = rows[from..]
                .iter()
                .take_while(|row| row.block == at)
                .count();
            let own = from..from + count;
            from = own.end;
            File {
                name: block.name.clone(),
                letters: block.letters,
                rows: own,
                is_open: is_open || block.name.is_none(),
            }
        });
        Sent {
            files: files.collect(),
            shown: out.shown().into(),
            rows: rows.into(),
        }
    }

    /// How many lines the list has now.
    pub fn count(&self) -> usize {
        self.files.iter().map(File::count).sum()
    }

    /// The line `at` of the list.
    pub fn line(&self, at: usize) -> Option<Line> {
        let mut at = at;
        for (block, file) in self.files.iter().enumerate() {
            if at >= file.count() {
                at -= file.count();
                continue;
            }
            if let (Some(name), 0) = (&file.name, at) {
                return Some(Line::File {
                    name: name.clone(),
                    letters: words::ai_letters(file.letters),
                    is_open: file.is_open,
                    block,
                });
            }
            let row = file.rows.start + at - usize::from(file.name.is_some());
            let text = &self.shown[self.rows[row].at.clone()];
            return Some(Line::Text(text.replace('\t', TAB)));
        }
        None
    }

    /// Unfolds what goes of the file `block`, or folds it again.
    pub fn flip(&mut self, block: usize) {
        if let Some(file) = self.files.get_mut(block) {
            file.is_open = !file.is_open;
        }
    }
}

impl File {
    fn count(&self) -> usize {
        let rows = if self.is_open { self.rows.len() } else { 0 };
        rows + usize::from(self.name.is_some())
    }
}

#[cfg(test)]
mod tests {
    use rf_ai::names::{self, File};
    use rf_ai::question::Language;
    use rf_ai::{Errand, Grade, NoVeil, Service, To, prepare};

    use super::*;

    /// What goes out to name `files`, each a name and its text, after the sentence `how`.
    fn outgoing(how: &str, files: &[(&str, &str)]) -> Outgoing {
        let files = (1..).zip(files).map(|(id, (name, text))| File {
            id,
            stem: (*name).to_owned(),
            extension: "txt".to_owned(),
            changed: None,
            text: (*text).to_owned(),
            is_cut: false,
        });
        let wish = names::Wish {
            how: how.to_owned(),
            files: files.collect(),
            language: Language::Korean,
        };
        let to = To {
            service: Service::Claude,
            grade: Grade::Good,
            spare: false,
            is_free: false,
        };
        prepare(&Errand::Names(wish), to, &mut NoVeil).expect("not too much")
    }

    fn width(row: &str) -> usize {
        row.chars().map(cells).sum()
    }

    #[test]
    fn rows_hold_every_letter_once() {
        let long = "가나다라 마바사 ".repeat(40) + &"x".repeat(90) + "\n\n\tㄱ\u{1F600}끝\n";
        let out = outgoing(
            "날짜를 앞에",
            &[("보고서", &long), ("둘째", "a\nb"), ("셋째", "")],
        );
        for wide in [1, 2, 7, 40, 1000] {
            let rows = rows(&out, wide);
            let (mut text, mut end) = (String::new(), 0);
            for row in &rows {
                // Between two rows there is nothing, or the end of a line.
                let between = &out.shown()[end..row.at.start];
                assert!(matches!(between, "" | "\n"), "{wide}");
                text.push_str(between);
                let own = &out.shown()[row.at.clone()];
                text.push_str(own);
                end = row.at.end;
                // Only a letter that alone is wider has a row to itself.
                assert!(width(own) <= wide || own.chars().count() == 1, "{wide}");
                assert!(out.blocks()[row.block].at.contains(&row.at.start) || own.is_empty());
            }
            assert_eq!(text, out.shown(), "{wide}");
            assert!(rows.is_sorted_by_key(|row| row.block), "{wide}");
        }
        // It goes on behind a blank where there is one.
        let out = outgoing("one two three", &[]);
        let rows: Vec<&str> = rows(&out, 9)
            .iter()
            .map(|row| &out.shown()[row.at.clone()])
            .collect();
        assert_eq!(rows, ["one two ", "three"]);
    }

    #[test]
    fn several_files_are_folded_and_one_is_not() {
        let text = |line: Option<Line>| match line {
            Some(Line::Text(text)) => text,
            Some(Line::File { name, is_open, .. }) => format!("{name} {is_open}"),
            None => String::new(),
        };
        let all = |sent: &Sent| -> Vec<String> {
            assert_eq!(text(sent.line(sent.count())), "");
            (0..sent.count()).map(|at| text(sent.line(at))).collect()
        };
        let one = Sent::new(&outgoing("", &[("a", "x\ty")]), 40);
        let lines = all(&one);
        assert!(lines[0].ends_with(" true"), "{lines:?}");
        assert_eq!(lines.last().map(String::as_str), Some("x    y"));

        let mut two = Sent::new(&outgoing("how", &[("a", "x"), ("b", "y")]), 40);
        let folded = all(&two);
        assert_eq!(folded.len(), 3, "{folded:?}");
        assert_eq!(folded[0], "how");
        assert!(folded[1].ends_with(" false") && folded[2].ends_with(" false"));
        two.flip(1);
        let open = all(&two);
        assert!(open.len() > 3 && open[1].ends_with(" true") && open.contains(&"x".to_owned()));
        assert!(!open.contains(&"y".to_owned()), "{open:?}");
        two.flip(1);
        assert_eq!(all(&two), folded);
        assert!(!format!("{two:?} {:?}", two.line(0)).contains("how"));
    }
}
