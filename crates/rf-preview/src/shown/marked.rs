//! A document in Markdown as its parts: headings, paragraphs, lists, quotes, code and tables.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use super::{Kind, Language, Line, Look, Reader, Span, Tone, width};

/// The deepest list and quote that is read as one; a line with more signs shows as it is.
const DEEPEST: usize = 32;
/// The most letters of a cell that keep their place under each other.
const WIDEST: usize = 40;

/// The lines of the document `text`.
pub(super) fn lines(text: &str) -> Vec<Line> {
    if text.lines().any(is_too_deep) {
        return super::coded(None, text);
    }
    let mut made = Made::default();
    let mut text = text;
    if let Some((about, rest)) = about(text) {
        made.code = Some((about.to_owned(), Language::called("yaml")));
        made.end_code();
        text = rest;
    }
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for event in Parser::new_ext(text, options) {
        made.take(event);
    }
    made.end_line();
    while made.lines.last().is_some_and(is_gap) {
        made.lines.pop();
    }
    made.lines
}

/// What a document says of itself before its text, between two lines of `---`, and the text. The
/// parser would take any two such lines for that, and looks for the second one from each.
fn about(text: &str) -> Option<(&str, &str)> {
    let mut lines = text.split_inclusive('\n');
    let first = lines.next()?;
    let mut at = first.len();
    for (index, line) in lines.enumerate() {
        match line.trim_end() {
            "---" | "..." if first.trim_end() == "---" && index > 0 => {
                return Some((&text[first.len()..at], &text[at + line.len()..]));
            }
            "" if index == 0 => return None,
            _ => at += line.len(),
        }
    }
    None
}

/// The empty line between two parts.
fn is_gap(line: &Line) -> bool {
    line.spans.is_empty() && line.kind == Kind::Text
}

/// Whether so many quotes and lists begin in `line` that nobody wrote it to be read.
fn is_too_deep(line: &str) -> bool {
    let sign = |letter: &char| matches!(letter, '>' | '-' | '*' | '+' | ' ' | '\t');
    let signs = line.chars().take_while(sign);
    signs.filter(|it| matches!(it, '>' | '+')).count() > DEEPEST
        || line.len() - line.trim_start().len() > 4 * DEEPEST
        || {
            let marks = line
                .split_whitespace()
                .take_while(|it| matches!(*it, "-" | "*"));
            marks.count() > DEEPEST
        }
}

/// The lines so far, and what the next letters are in.
#[derive(Default)]
struct Made {
    lines: Vec<Line>,
    line: Option<Line>,
    /// The number of the next item of each list, when it has numbers.
    lists: Vec<Option<u64>>,
    quotes: usize,
    bold: usize,
    italic: usize,
    struck: usize,
    links: usize,
    /// A block of code: its letters, and its language.
    code: Option<(String, Option<&'static Language>)>,
    /// A picture: what it is called.
    picture: Option<String>,
    table: Vec<Vec<String>>,
    /// Signs that come before anything else of an item.
    mark: Option<String>,
}

impl Made {
    fn take(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.text(&text, Tone::Plain),
            Event::Code(text) | Event::InlineMath(text) | Event::DisplayMath(text) => {
                self.text(&text, Tone::Code);
            }
            Event::Html(text) => {
                for line in text.split_inclusive('\n') {
                    self.text(line.trim_end(), Tone::Quiet);
                    if line.ends_with('\n') {
                        self.end_line();
                    }
                }
            }
            Event::InlineHtml(text) => self.text(&text.replace('\n', " "), Tone::Quiet),
            Event::SoftBreak => self.text(" ", Tone::Plain),
            Event::HardBreak => self.end_line(),
            Event::Rule => {
                self.gap();
                self.lines.push(Line {
                    kind: Kind::Rule,
                    ..self.blank()
                });
                self.gap();
            }
            Event::TaskListMarker(done) => {
                self.mark = Some(if done { "☑ " } else { "☐ " }.to_owned());
            }
            Event::FootnoteReference(name) => self.text(&format!("[{name}]"), Tone::Link),
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph if self.lists.is_empty() => self.gap(),
            Tag::Heading { level, .. } => {
                self.gap();
                self.line = Some(Line {
                    kind: Kind::Heading(level as u8),
                    ..self.blank()
                });
            }
            Tag::BlockQuote(_) => {
                self.gap();
                self.quotes += 1;
            }
            Tag::CodeBlock(kind) => {
                self.gap();
                let language = match kind {
                    CodeBlockKind::Fenced(name) => {
                        let name = name.split([' ', ',', '{']).next().unwrap_or_default();
                        Language::called(name)
                    }
                    CodeBlockKind::Indented => None,
                };
                self.code = Some((String::new(), language));
            }
            Tag::HtmlBlock => self.gap(),
            Tag::List(first) => {
                if self.lists.is_empty() {
                    self.gap();
                }
                self.end_line();
                self.lists.push(first);
            }
            Tag::Item => {
                self.end_line();
                self.mark = Some(match self.lists.last_mut() {
                    Some(Some(number)) => {
                        let mark = format!("{number}. ");
                        *number = number.saturating_add(1);
                        mark
                    }
                    _ => "• ".to_owned(),
                });
            }
            Tag::Table(_) => {
                self.gap();
                self.table.clear();
            }
            Tag::TableHead | Tag::TableRow => self.table.push(Vec::new()),
            Tag::TableCell => {
                if let Some(row) = self.table.last_mut() {
                    row.push(String::new());
                }
            }
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Strikethrough => self.struck += 1,
            Tag::Link { .. } => self.links += 1,
            Tag::Image { .. } => self.picture = Some(String::new()),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::HtmlBlock => {
                self.end_line();
                if self.lists.is_empty() {
                    self.gap();
                }
                if tag == TagEnd::Item {
                    self.mark = None;
                }
            }
            TagEnd::BlockQuote(_) => {
                self.end_line();
                self.quotes = self.quotes.saturating_sub(1);
                // What follows the last paragraph is no part of the quote.
                self.lines.pop_if(|line| is_gap(line));
                self.gap();
            }
            TagEnd::CodeBlock => self.end_code(),
            TagEnd::List(_) => {
                self.end_line();
                self.lists.pop();
                if self.lists.is_empty() {
                    self.gap();
                }
            }
            TagEnd::Table => self.end_table(),
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.struck = self.struck.saturating_sub(1),
            TagEnd::Link => self.links = self.links.saturating_sub(1),
            TagEnd::Image => {
                if let Some(name) = self.picture.take() {
                    let name = if name.is_empty() { "…" } else { &name };
                    self.text(&format!("🖼 {name}"), Tone::Quiet);
                }
            }
            _ => {}
        }
    }

    /// An empty line, where the next letters are.
    fn blank(&self) -> Line {
        Line {
            kind: Kind::Text,
            indent: u8::try_from(self.lists.len()).unwrap_or(u8::MAX),
            quoted: self.quotes > 0,
            spans: Vec::new(),
        }
    }

    fn text(&mut self, text: &str, tone: Tone) {
        if let Some((code, _)) = &mut self.code {
            code.push_str(text);
            return;
        }
        if let Some(name) = &mut self.picture {
            name.push_str(text);
            return;
        }
        if let Some(cell) = self.table.last_mut().and_then(|row| row.last_mut()) {
            cell.push_str(text);
            return;
        }
        let mut line = self.line.take().unwrap_or_else(|| self.blank());
        if let Some(mark) = self.mark.take() {
            line.spans.push(Span::new(mark, Tone::Quiet));
        }
        let look = Look {
            bold: self.bold > 0,
            italic: self.italic > 0,
            struck: self.struck > 0,
        };
        let tone = if self.links > 0 && tone == Tone::Plain {
            Tone::Link
        } else {
            tone
        };
        match line.spans.last_mut() {
            Some(last) if (last.tone, last.look) == (tone, look) => last.text.push_str(text),
            _ if text.is_empty() => {}
            _ => line.spans.push(Span {
                text: text.to_owned(),
                tone,
                look,
            }),
        }
        self.line = Some(line);
    }

    /// Ends the line, and the item without letters.
    fn end_line(&mut self) {
        if self.mark.is_some() && self.line.is_none() {
            self.text("", Tone::Plain);
        }
        let line = self.line.take();
        self.lines
            .extend(line.filter(|line| !line.spans.is_empty()));
    }

    /// Ends the line and leaves an empty one after it.
    fn gap(&mut self) {
        self.end_line();
        if self.lines.last().is_some_and(|line| !is_gap(line)) {
            self.lines.push(self.blank());
        }
    }

    fn end_code(&mut self) {
        let Some((code, language)) = self.code.take() else {
            return;
        };
        self.end_line();
        let mut reader = language.map(Reader::new);
        for line in code.lines() {
            let spans = match &mut reader {
                Some(reader) => reader.line(line),
                None => vec![Span::new(line, Tone::Plain)],
            };
            self.lines.push(Line {
                kind: Kind::Code,
                spans,
                ..self.blank()
            });
        }
        self.gap();
    }

    /// The rows of a table under each other, in letters that are all as wide.
    fn end_table(&mut self) {
        let table = std::mem::take(&mut self.table);
        let columns = table.iter().map(Vec::len).max().unwrap_or_default();
        let widest = |column: usize| {
            let cells = table.iter().filter_map(|row| row.get(column));
            cells.map(|cell| width(cell).min(WIDEST)).max()
        };
        let widths: Vec<usize> = (0..columns).filter_map(widest).collect();
        for (index, row) in table.iter().enumerate() {
            let mut spans = Vec::new();
            for (cell, wide) in row.iter().zip(&widths) {
                if !spans.is_empty() {
                    spans.push(Span::new(" │ ", Tone::Quiet));
                }
                let blanks = " ".repeat(wide.saturating_sub(width(cell)));
                let mut span = Span::new(format!("{cell}{blanks}"), Tone::Plain);
                span.look.bold = index == 0;
                spans.push(span);
            }
            self.lines.push(Line {
                kind: Kind::Code,
                spans,
                ..self.blank()
            });
        }
        self.gap();
    }
}
