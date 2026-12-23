//! The pieces of a text ([`rf_preview::shown`]) as the screens show them: each with the color its
//! meaning has in the theme ([`Tones`]), and the rows of a preview ([`ShownLines`]).
//!
//! A line becomes marked text here and nowhere else ([`styled`]), and every letter of a file is
//! escaped on its way: what a file says is never a mark.

use std::cell::RefCell;
use std::fmt;
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;

use rf_preview::shown::{Kind, Line, Look, Span, Table, Tone, hex};
use slint::{Model, ModelNotify, ModelRc, ModelTracker, SharedString, StyledText, VecModel};

use crate::PreviewLine;
use crate::format::format_size;
use crate::theme::{Rgba, Tokens};

/// What Slint takes for a gap to fill in a marked text; in a file it is a letter without a shape.
const GAP: char = '\u{e541}';
/// Stands on a line without letters, which would have no height.
const BLANK: &str = "\u{a0}";

/// The colors of what the pieces of a text mean, of a theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tones {
    text: Rgba,
    muted: Rgba,
    link: Rgba,
    letters: Rgba,
    number: Rgba,
    keyword: Rgba,
    tag: Rgba,
    /// The words of a language are bold, and links have a line under them: the theme tells nothing
    /// by colors alone.
    shapes: bool,
}

impl Tones {
    pub fn of(theme: &Tokens) -> Tones {
        let color = &theme.color;
        Tones {
            text: color.text,
            muted: color.muted,
            link: color.accent,
            letters: color.code_letters,
            number: color.code_number,
            keyword: color.code_keyword,
            tag: color.code_tag,
            shapes: theme.marks,
        }
    }

    /// The color of `tone`; none for what has that of the text.
    fn color(&self, tone: Tone) -> Option<Rgba> {
        let color = match tone {
            Tone::Plain | Tone::Code => return None,
            Tone::Comment | Tone::Quiet => self.muted,
            Tone::Letters => self.letters,
            Tone::Number => self.number,
            Tone::Keyword => self.keyword,
            Tone::Tag => self.tag,
            Tone::Link => self.link,
        };
        (color != self.text).then_some(color)
    }

    fn look(&self, span: &Span) -> Look {
        Look {
            bold: span.look.bold || (self.shapes && span.tone == Tone::Keyword),
            ..span.look
        }
    }
}

/// `line` as marked text with the colors of `tones`: its letters, all of them and nothing else.
/// Blanks at its end are left out, and what does not show (a control character) is a blank.
pub fn styled(line: &Line, tones: &Tones) -> StyledText {
    let mut marked = String::new();
    let mut any = false;
    for span in &line.spans {
        any |= mark(&mut marked, span, line.quoted, tones);
    }
    if marked.is_empty() {
        return StyledText::from_plain_text(BLANK);
    }
    let plain = || StyledText::from_plain_text(&visible(&line.text()));
    if any {
        // It cannot fail: what is written here has nothing Slint does not know.
        StyledText::from_markdown(&marked).unwrap_or_else(|_| plain())
    } else {
        plain()
    }
}

/// `text` as marked text, whose parts mean what `parts` says, each up to a byte of it.
pub fn toned(text: &str, parts: &[(usize, Tone)], tones: &Tones) -> StyledText {
    let mut from = 0;
    let spans = parts.iter().map(|(to, tone)| {
        let part = text.get(from..*to).unwrap_or_default();
        from = *to;
        Span::new(part, *tone)
    });
    let line = Line {
        spans: spans.collect(),
        ..Line::default()
    };
    styled(&line, tones)
}

/// Adds `span` to `marked`; whether it has a mark.
fn mark(marked: &mut String, span: &Span, quoted: bool, tones: &Tones) -> bool {
    let text = visible(&span.text);
    let inner = text.trim();
    if inner.is_empty() {
        letters(marked, &text);
        return false;
    }
    let look = tones.look(span);
    let color = tones.color(span.tone);
    let code = span.tone == Tone::Code && !inner.contains('`');
    let line = tones.shapes && span.tone == Tone::Link;
    let stands_out = look.bold || look.italic || look.struck || line;
    if color.is_none() && !code && !stands_out {
        letters(marked, &text);
        return false;
    }
    let (before, after) = text.split_once(inner).unwrap_or_default();
    letters(marked, before);
    // Between two of these tags the marks of a look are always marks, whatever letters stand
    // beside them: so a look has a color too, even that of the text.
    let own = if quoted { tones.muted } else { tones.text };
    let Rgba {
        red, green, blue, ..
    } = color.unwrap_or(own);
    let _ = write!(marked, "<font color=\"#{red:02x}{green:02x}{blue:02x}\">");
    let marks = [(look.struck, "~~"), (look.bold, "**"), (look.italic, "*")];
    let marks = marks.iter().filter(|(has, _)| *has).map(|(_, mark)| *mark);
    marked.push_str(if line { "<u>" } else { "" });
    marked.extend(marks.clone());
    if code {
        let _ = write!(marked, "`{inner}`");
    } else {
        letters(marked, inner);
    }
    marked.extend(marks.rev());
    marked.push_str(if line { "</u>" } else { "" });
    marked.push_str("</font>");
    letters(marked, after);
    true
}

/// `text` without what has no shape of its own and what Slint would take for a gap.
fn visible(text: &str) -> String {
    let letter = |letter: char| match letter {
        GAP => char::REPLACEMENT_CHARACTER,
        letter if letter.is_control() => ' ',
        letter => letter,
    };
    text.chars().map(letter).collect()
}

/// Adds the letters of `text` as they are.
fn letters(marked: &mut String, text: &str) {
    for letter in text.chars() {
        match letter {
            // Blanks at the start of a text would be left out, or make it something else.
            ' ' if marked.is_empty() || marked.ends_with("&#32;") => marked.push_str("&#32;"),
            _ => {
                if letter.is_ascii_punctuation() {
                    marked.push('\\');
                }
                marked.push(letter);
            }
        }
    }
}

/// What the rows of a preview are made of.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Rows {
    #[default]
    None,
    Lines(Arc<[Line]>),
    Table(Arc<Table>),
    /// Bytes, so many in a row.
    Bytes(Arc<[u8]>, usize),
    /// What is in an archive.
    Items(Arc<[Item]>),
}

/// An item of an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    /// The name of its icon ([`file_icon`](crate::format::file_icon)).
    pub icon: &'static str,
    /// How many folders of the archive it is in.
    pub depth: u8,
    /// How large it is, a file.
    pub size: Option<u64>,
}

/// The rows of a preview, each made when the screen asks for it: a file has thousands of them,
/// and a few dozen show.
pub struct ShownLines {
    rows: RefCell<Rows>,
    tones: RefCell<Tones>,
    notify: ModelNotify,
}

impl fmt::Debug for ShownLines {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShownLines")
            .field("rows", &self.row_count())
            .finish_non_exhaustive()
    }
}

impl ShownLines {
    pub fn new(tones: Tones) -> ShownLines {
        ShownLines {
            rows: RefCell::default(),
            tones: RefCell::new(tones),
            notify: ModelNotify::default(),
        }
    }

    /// Other rows, from the first.
    pub fn show(&self, rows: Rows) {
        self.rows.replace(rows);
        self.notify.reset();
    }

    /// The same rows with other colors.
    pub fn color(&self, tones: Tones) {
        if self.tones.replace(tones) != tones {
            self.notify.reset();
        }
    }

    fn line(&self, line: &Line) -> PreviewLine {
        PreviewLine {
            text: line.text().trim().into(),
            marked: styled(line, &self.tones.borrow()),
            code: line.kind == Kind::Code,
            heading: match line.kind {
                Kind::Heading(level) => i32::from(level),
                _ => 0,
            },
            rule: line.kind == Kind::Rule,
            quoted: line.quoted,
            indent: i32::from(line.indent),
            ..PreviewLine::default()
        }
    }
}

impl Model for ShownLines {
    type Data = PreviewLine;

    fn row_count(&self) -> usize {
        match &*self.rows.borrow() {
            Rows::None => 0,
            Rows::Lines(lines) => lines.len(),
            Rows::Table(table) => table.rows.len(),
            Rows::Bytes(bytes, width) => bytes.len().div_ceil(*width),
            Rows::Items(items) => items.len(),
        }
    }

    fn row_data(&self, row: usize) -> Option<PreviewLine> {
        match &*self.rows.borrow() {
            Rows::None => None,
            Rows::Lines(lines) => lines.get(row).map(|line| self.line(line)),
            Rows::Table(table) => {
                let cells = table.rows.get(row)?.iter();
                let cells: Vec<SharedString> = cells.map(|cell| visible(cell).into()).collect();
                Some(PreviewLine {
                    cells: ModelRc::from(Rc::new(VecModel::from(cells))),
                    titles: row == 0,
                    ..PreviewLine::default()
                })
            }
            Rows::Bytes(bytes, width) => {
                let bytes = bytes.chunks(*width).nth(row)?;
                let at = u64::try_from(row.checked_mul(*width)?).ok()?;
                Some(self.line(&hex::line(at, bytes, *width)))
            }
            Rows::Items(items) => items.get(row).map(|item| PreviewLine {
                text: visible(&item.name).into(),
                icon: item.icon.into(),
                indent: i32::from(item.depth),
                size: item.size.map(format_size).unwrap_or_default().into(),
                ..PreviewLine::default()
            }),
        }
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

#[cfg(test)]
mod tests {
    use i_slint_core::styled_text::get_raw_text;
    use rf_preview::shown::{Shown, shown};

    use super::*;
    use crate::theme::{Builtin, contrast};

    fn tones(theme: Builtin) -> Tones {
        Tones::of(&theme.tokens())
    }

    /// The letters `line` shows with the colors of `tones`.
    fn letters_of(line: &Line, tones: &Tones) -> String {
        get_raw_text(&styled(line, tones)).into_owned()
    }

    fn lines(name: &str, text: &str) -> Vec<Line> {
        match shown(name, text, true) {
            Shown::Lines(lines) => lines,
            Shown::Table(table) => panic!("a table: {table:?}"),
        }
    }

    /// Every line of `text` shows its own letters, in a theme with colors and in the one without.
    fn stays(name: &str, text: &str) {
        for line in lines(name, text) {
            for theme in [Builtin::Light, Builtin::HighContrast] {
                let mut wanted = visible(&line.text());
                if wanted.is_empty() {
                    wanted.push_str(BLANK);
                }
                let got = letters_of(&line, &tones(theme));
                let [got, wanted] = [&got, &wanted].map(|text| text.trim_end_matches(' '));
                assert_eq!(got, wanted, "{name}: {line:?}");
            }
        }
    }

    #[test]
    fn letters_of_a_file_are_never_marks() {
        let hostile = [
            r##"<font color="#ff0000">red</font>"##,
            "<u>under</u> <b>x</b> <!-- no --> <?php ?>",
            "**bold** __bold__ *it* _it_ ~~gone~~ `code` ``two``",
            "[a](https://example.com) ![b](c.png) <https://example.com> [x]: y",
            "&lt; &amp; &#32; &nbsp; &copy;",
            "- one",
            "    indented",
            "\tand a tab",
            "1. first",
            "1) first",
            "+ plus",
            "# heading",
            "> quote",
            "---",
            "===",
            "***",
            "| a | b |",
            "```rust",
            "\\* \\\\ \\",
            "- [ ] to do",
            "$x$ [^1] {{x}} :smile:",
            "   ",
            "a \u{e541} b",
            "\u{c}form\u{b}feed\u{0}",
            "let s = \"**a** <b>\"; // *c* `d`",
            "def f(): return '\\'' # <i>",
        ];
        for text in hostile {
            for name in ["a.txt", "a.rs", "a.py", "a.html", "a.md", "a.json", "a.css"] {
                stays(name, text);
            }
        }
        // Two thousand lines of what makes marks, in no order.
        let parts = [
            "*", "**", "_", "~~", "`", "``", "<", ">", "</", "font", "u", "&", "#", ";", "[", "]",
            "(", ")", "!", "\\", "\"", "'", "//", "/*", "*/", " ", "  ", "a", "가", "1", ".", "-",
            "=", "fn", "return", "|", ":", "\u{a0}", "\u{3000}", "“", "”", "\u{200b}",
        ];
        let mut seed = 0x9e37_79b9_u32;
        for round in 0..2_000 {
            let mut text = String::new();
            for _ in 0..=(round % 23) {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                text.push_str(parts[seed as usize % parts.len()]);
            }
            for name in ["a.rs", "a.md", "a.html"] {
                stays(name, &text);
            }
        }
    }

    #[test]
    fn what_stands_out_does_so_beside_any_letter() {
        let look = |bold, italic, struck| Look {
            bold,
            italic,
            struck,
        };
        let tones = tones(Builtin::Light);
        let words = ["a", "(a", "a)", "*", "“가”", "\\", "`x`", "~"];
        for before in words {
            for word in words {
                for (bold, italic, struck) in [
                    (true, false, false),
                    (false, true, false),
                    (true, true, true),
                ] {
                    let span = |text: &str, look| Span {
                        text: text.to_owned(),
                        tone: Tone::Plain,
                        look,
                    };
                    let line = Line {
                        spans: vec![
                            span(before, look(!bold, false, false)),
                            span(word, look(bold, italic, struck)),
                            span(before, Look::default()),
                        ],
                        ..Line::default()
                    };
                    let shown = styled(&line, &tones);
                    assert_eq!(get_raw_text(&shown), format!("{before}{word}{before}"));
                    assert_ne!(shown, StyledText::from_plain_text(&line.text()));
                }
            }
        }
    }

    #[test]
    fn each_theme_tells_the_tones_apart() {
        let far = |a: Rgba, b: Rgba| {
            let part = |a: u8, b: u8| u32::from(a.abs_diff(b));
            part(a.red, b.red) + part(a.green, b.green) + part(a.blue, b.blue)
        };
        for theme in [Builtin::Light, Builtin::Dark] {
            let tokens = theme.tokens();
            let of = Tones::of(&tokens);
            let all = [
                of.text, of.muted, of.link, of.letters, of.number, of.keyword, of.tag,
            ];
            for (at, color) in all.iter().enumerate() {
                let ratio = contrast(*color, tokens.color.panel);
                assert!(ratio >= 4.5, "{theme:?} {at}: {ratio:.2}");
                for other in &all[at + 1..] {
                    assert!(
                        far(*color, *other) >= 60,
                        "{theme:?} {at}: {color:?} {other:?}"
                    );
                }
            }
        }
        // High contrast tells nothing by a color: the words of the language are bold.
        let of = tones(Builtin::HighContrast);
        for tone in [Tone::Letters, Tone::Number, Tone::Keyword, Tone::Tag] {
            assert_eq!(of.color(tone), None);
        }
        let line = &lines("a.rs", "let x = \"a\";")[0];
        let bold = StyledText::from_markdown("<font color=\"#ffffff\">**let**</font> x \\= \"a\";");
        assert_eq!(styled(line, &of), bold.expect("marks"));
        let link = &lines("a.md", "[a **b**](c)")[0];
        let under = |tones: &Tones| {
            let Rgba {
                red, green, blue, ..
            } = tones.link;
            let color = format!("#{red:02x}{green:02x}{blue:02x}");
            StyledText::from_markdown(&format!(
                "<font color=\"{color}\"><u>a</u></font> <font color=\"{color}\"><u>**b**</u></font>"
            ))
        };
        assert_eq!(styled(link, &of), under(&of).expect("marks"));
        let light = tones(Builtin::Light);
        assert_ne!(styled(link, &light), under(&light).expect("marks"));
    }

    #[test]
    fn rows_are_made_as_they_are_asked_for() {
        let model = ShownLines::new(tones(Builtin::Light));
        assert_eq!((model.row_count(), model.row_data(0)), (0, None));
        model.show(Rows::Lines(
            lines("a.md", "# 제목\n\n> 인용\n\n---\n").into(),
        ));
        let row = |at| model.row_data(at).expect("a row");
        let kinds: Vec<_> = (0..model.row_count()).map(row).collect();
        assert_eq!(kinds[0].text, "제목");
        assert_eq!((kinds[0].heading, kinds[0].code), (1, false));
        assert!(kinds.iter().any(|row| row.quoted && row.text == "인용"));
        assert!(kinds.iter().any(|row| row.rule));

        let Shown::Table(table) = shown("a.csv", "이름,값\n가,1\n나,2\n", true) else {
            panic!("no table");
        };
        model.show(Rows::Table(table.into()));
        assert_eq!(model.row_count(), 3);
        assert!(row(0).titles && !row(1).titles);
        assert_eq!(row(2).cells.iter().collect::<Vec<_>>(), ["나", "2"]);

        let bytes: Vec<u8> = (0..=20).collect();
        model.show(Rows::Bytes(bytes.into(), 8));
        assert_eq!(model.row_count(), 3);
        assert_eq!(row(2).text, "0010 10 11 12 13 14          .....");
        assert_eq!(model.row_data(3), None);
    }

    #[test]
    fn other_colors_make_the_rows_anew() {
        let model = ShownLines::new(tones(Builtin::Light));
        model.show(Rows::Lines(lines("a.rs", "fn main() {}").into()));
        let light = model.row_data(0).expect("a row");
        model.color(tones(Builtin::Dark));
        let dark = model.row_data(0).expect("a row");
        assert_eq!(light.text, dark.text);
        assert_ne!(light.marked, dark.marked);
    }
}
