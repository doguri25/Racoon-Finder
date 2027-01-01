//! What is written in a 한글 document: a line for each paragraph, and one for each row of a table.
//!
//! `rhwp` tells the text of a page as the page shows it, a line for each line on the paper. A sentence
//! that is to be searched, or written into another document, has no breaks where the paper ended.

use std::collections::{BTreeMap, HashSet};

use rhwp::model::document::Document;
use rhwp::renderer::composer::pua_to_text_surface;
use rhwp::renderer::layout::CellContext;
use rhwp::renderer::render_tree::{RenderNode, RenderNodeType, TableNode, TextRunNode};

use super::written;

/// The most empty columns that are kept between two cells. No table on paper has as many, and a file
/// may say any number.
const COLUMNS: u16 = 250;

/// What the cells of a table say, by the numbers of its rows and its columns.
pub(super) type Rows = BTreeMap<u16, BTreeMap<u16, String>>;

/// The text of a document, of which the pages come one after another ([`Words::page`]).
#[derive(Default)]
pub(super) struct Words<'a> {
    text: String,
    /// A line has begun, and has not ended.
    open: bool,
    /// The paragraph of that line, once it is known: a picture of a formula does not say all of it.
    whose: Option<Paragraph>,
    /// The notes at the feet of the pages, until the paragraph that is open ends.
    notes: String,
    /// Nobody asks for those.
    without_notes: bool,
    /// Where the text of each page begins, and whether that page shows any, when somebody asks for them
    /// one by one. A paragraph is whole on the page that it begins on, and so is a row of a table.
    pages: Vec<(usize, bool)>,
    /// How many of the last of them begin behind the paragraph that is open.
    waiting: usize,
    /// The document itself, of which those pages are, and the tables that the last of them show.
    document: Option<&'a Document>,
    tables: Vec<Begun>,
    /// The page shows the rest of a row that began before it, or a head of a table once more.
    shows_more: bool,
}

/// A table that may go on on the next page.
struct Begun {
    /// Its section, its paragraph, and its place in that.
    place: [usize; 3],
    /// What the document says that is in it.
    rows: Rows,
    /// The rows that were on a page so far.
    had: HashSet<u16>,
    /// The number of the last page that shows some of it.
    page: usize,
}

#[derive(PartialEq)]
struct Paragraph {
    section: Option<usize>,
    index: Option<usize>,
    cell: Option<CellContext>,
}

impl<'a> Words<'a> {
    /// For the pages of `document`, each of which is asked for by itself, without the notes at its foot.
    pub fn of_pages(document: &'a Document) -> Words<'a> {
        Words {
            without_notes: true,
            document: Some(document),
            ..Words::default()
        }
    }

    pub fn page(&mut self, page: &RenderNode) {
        for part in &page.children {
            self.take(part);
        }
    }

    /// Takes the next of those pages.
    pub fn own_page(&mut self, page: &RenderNode) {
        self.waiting += usize::from(self.open);
        let begin = self.text.len();
        let before = self.pages.len();
        self.tables.retain(|table| table.page >= before);
        self.pages.push((begin, false));
        self.shows_more = false;
        self.page(page);
        let shows = self.shows_more || !self.text[begin..].trim().is_empty();
        if let Some(last) = self.pages.last_mut() {
            last.1 = shows;
        }
    }

    /// How many letters there are at least.
    pub fn at_least(&self) -> usize {
        self.text.len() / char::MAX.len_utf8()
    }

    /// The text of each page, and whether the page shows any: one in the midst of a paragraph has none of
    /// its own.
    pub fn finish_pages(mut self) -> Vec<(String, bool)> {
        self.end();
        let ends = self.pages.iter().skip(1).map(|page| page.0);
        let ends: Vec<usize> = ends.chain([self.text.len()]).collect();
        let pages = self.pages.iter().zip(ends);
        let own = |((begin, shows), end): (&(usize, bool), usize)| {
            (self.text[*begin..end].to_owned(), *shows)
        };
        pages.map(own).collect()
    }

    pub fn finish(mut self) -> String {
        self.end();
        self.text
    }

    fn take(&mut self, node: &RenderNode) {
        match &node.node_type {
            // They are the same on every page.
            RenderNodeType::Header | RenderNodeType::Footer | RenderNodeType::MasterPage => return,
            RenderNodeType::FootnoteArea if self.without_notes => return,
            RenderNodeType::FootnoteArea => {
                self.notes.push_str(&self.of(node));
                if !self.open {
                    self.end();
                }
                return;
            }
            RenderNodeType::Table(table) => return self.table(node, table),
            RenderNodeType::TextRun(run) => self.run(run),
            RenderNodeType::FootnoteMarker(_) if self.without_notes => {}
            RenderNodeType::FootnoteMarker(marker) => self.beside(&marker.text),
            RenderNodeType::FormObject(form) if form.text.is_empty() => self.beside(&form.caption),
            RenderNodeType::FormObject(form) => self.beside(&form.text),
            // As it is typed in the formula editor.
            RenderNodeType::Equation(formula) => self.beside(formula.script.trim()),
            _ => {}
        }
        for part in &node.children {
            self.take(part);
        }
    }

    fn run(&mut self, run: &TextRunNode) {
        let own = Paragraph {
            section: run.section_index,
            index: run.para_index,
            cell: run.cell_context.clone(),
        };
        if self.whose.as_ref().is_some_and(|other| *other != own) {
            self.end();
        }
        self.open = true;
        self.whose = Some(own);
        self.text
            .push_str(&pua_to_text_surface(run.display_or_text()));
        if run.is_para_end || run.is_line_break_end {
            self.end();
        }
    }

    /// Something in a line that is not letters of its own.
    fn beside(&mut self, text: &str) {
        if !text.is_empty() {
            self.open = true;
            self.text.push_str(text);
        }
    }

    fn end(&mut self) {
        if self.open {
            self.text.push('\n');
        }
        self.open = false;
        self.whose = None;
        self.text.push_str(&std::mem::take(&mut self.notes));
        let at = self.text.len();
        let waiting = self.pages.iter_mut().rev().take(self.waiting);
        waiting.for_each(|page| page.0 = at);
        self.waiting = 0;
    }

    fn table(&mut self, node: &RenderNode, of: &TableNode) {
        self.end();
        let mut rows = Rows::new();
        for part in &node.children {
            if let RenderNodeType::TableCell(cell) = &part.node_type {
                let row = rows.entry(cell.row).or_default();
                row.entry(cell.col).or_default().push_str(&self.of(part));
            }
        }
        self.keep_whole(of, &mut rows);
        self.text.push_str(&table(&rows));
        // The title of the table, for one.
        for part in &node.children {
            if !matches!(part.node_type, RenderNodeType::TableCell(_)) {
                self.take(part);
            }
        }
    }

    /// Leaves those of `rows`, which a page shows of the table `of`, that no page had before, and has them
    /// whole: where a page ends in the midst of a row, each cell goes on on the next one, and that may begin
    /// with the head of the table again.
    fn keep_whole(&mut self, of: &TableNode, rows: &mut Rows) {
        let place = (of.section_index, of.para_index, of.control_index);
        // One in a cell is a part of what that cell says.
        let (Some(document), (Some(section), Some(paragraph), Some(control)), None) =
            (self.document, place, &of.cell_context)
        else {
            return;
        };
        let place = [section, paragraph, control];
        let mut tables = self.tables.iter();
        let at = tables.position(|table| table.place == place);
        let at = at.unwrap_or(self.tables.len());
        if at == self.tables.len() {
            let Some(rows) = written::rows(document, place) else {
                return;
            };
            self.tables.push(Begun {
                place,
                rows,
                had: HashSet::new(),
                page: 0,
            });
        }
        let table = &mut self.tables[at];
        table.page = self.pages.len();
        rows.retain(|number, shown| {
            if !has_words(shown) {
                return true;
            }
            if !table.had.insert(*number) {
                self.shows_more = true;
                return false;
            }
            if let Some(whole) = table.rows.get(number)
                && !is_whole(shown, whole)
            {
                shown.clone_from(whole);
            }
            true
        });
    }

    /// What is written in `node` alone.
    fn of(&self, node: &RenderNode) -> String {
        let mut words = Words {
            without_notes: self.without_notes,
            ..Words::default()
        };
        words.page(node);
        words.finish()
    }
}

/// Whether a page shows all that is in the row `whole`. Numbers that count by themselves are only there.
fn is_whole(shown: &BTreeMap<u16, String>, whole: &BTreeMap<u16, String>) -> bool {
    let letters = |text: &str| -> String { text.split_whitespace().collect() };
    whole.iter().all(|(column, whole)| {
        let shown = shown.get(column).map_or("", String::as_str);
        letters(shown).contains(&letters(whole))
    })
}

/// The text of a table whose cells say `rows`. Cells with a line each stand beside each other, with tabs between them, as a workbook takes them. In 한글 a table is
/// also a frame around some text: there the cells come one after another.
pub(super) fn table(rows: &Rows) -> String {
    let mut text = String::new();
    for row in rows.values().filter(|row| has_words(row)) {
        if row.values().all(|cell| cell.trim_end().lines().count() < 2) {
            let mut column = 0;
            for (at, cell) in row {
                for _ in 0..(at - column).min(COLUMNS) {
                    text.push('\t');
                }
                column = *at;
                text.push_str(cell.trim_end());
            }
            text.push('\n');
        } else {
            for cell in row.values() {
                text.push_str(cell);
            }
        }
    }
    text
}

fn has_words(row: &BTreeMap<u16, String>) -> bool {
    row.values().any(|cell| !cell.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use rhwp::DocumentCore;
    use rhwp::document_core::TableCreationOptions;
    use rhwp::model::control::Control;

    use super::*;

    fn blank() -> DocumentCore {
        let mut document = DocumentCore::new_empty();
        document.create_blank_document_native().expect("made");
        document
    }

    fn words(document: &DocumentCore) -> String {
        let mut words = Words::default();
        for page in 0..document.page_count() {
            let page = document.build_page_render_tree(page).expect("a page");
            words.page(&page.root);
        }
        words.finish()
    }

    /// Writes `lines`, a paragraph each, after one another from the start.
    fn write(document: &mut DocumentCore, lines: &[&str]) {
        for (at, line) in lines.iter().enumerate() {
            document
                .insert_text_native(0, at, 0, line)
                .expect("written");
            if at + 1 < lines.len() {
                let end = line.chars().count();
                document
                    .split_paragraph_native(0, at, end, None)
                    .expect("parted");
            }
        }
    }

    /// Puts a table at the end of the paragraph `at`, with `cells`, each of some paragraphs. When it is
    /// `parted`, it goes on on the next page where one ends, which begins with its first row again.
    fn put_table(
        document: &mut DocumentCore,
        at: usize,
        columns: u16,
        cells: &[&[&str]],
        parted: bool,
    ) {
        let end = document.document().sections[0].paragraphs[at]
            .text
            .chars()
            .count();
        let rows = u16::try_from(cells.len()).expect("few") / columns;
        let options = TableCreationOptions {
            repeat_header: parted.then_some(true),
            ..TableCreationOptions::default()
        };
        document
            .create_table_with_options_native(0, at, end, rows, columns, &options)
            .expect("a table");
        let paragraphs = &document.document().sections[0].paragraphs;
        let (owner, control) = paragraphs
            .iter()
            .enumerate()
            .find_map(|(at, paragraph)| {
                let is_table = |control: &Control| matches!(control, Control::Table(_));
                Some((at, paragraph.controls.iter().position(is_table)?))
            })
            .expect("it is there");
        for (cell, lines) in cells.iter().enumerate() {
            for (at, line) in lines.iter().enumerate() {
                document
                    .insert_text_in_cell_native(0, owner, control, cell, at, 0, line)
                    .expect("written");
                if at + 1 < lines.len() {
                    let end = line.chars().count();
                    document
                        .split_paragraph_in_cell_native(0, owner, control, cell, at, end, None)
                        .expect("parted");
                }
            }
        }
    }

    #[test]
    fn a_paragraph_is_one_line_on_as_many_pages_as_it_is() {
        let long = "동해 물과 백두산이 마르고 닳도록 하느님이 보우하사 우리나라 만세 ".repeat(150);
        let mut document = blank();
        write(&mut document, &["제목", "", &long, "끝"]);
        assert!(document.page_count() > 1, "it is longer than a page");
        assert_eq!(words(&document), format!("제목\n\n{long}\n끝\n"));
    }

    #[test]
    fn a_row_is_a_line_with_tabs_between_its_cells() {
        let mut document = blank();
        write(&mut document, &["회비"]);
        put_table(
            &mut document,
            0,
            3,
            &[&["이름"], &["달"], &["낸 돈"], &["하늘"], &[""], &["3,000"]],
            false,
        );
        let text = words(&document);
        assert!(
            text.contains("회비\n이름\t달\t낸 돈\n하늘\t\t3,000\n"),
            "{text:?}"
        );
    }

    /// The pages of `document`, each by itself.
    fn pages(document: &DocumentCore) -> Vec<(String, bool)> {
        let mut words = Words::of_pages(document.document());
        for page in 0..document.page_count() {
            let page = document.build_page_render_tree(page).expect("a page");
            words.own_page(&page.root);
        }
        words.finish_pages()
    }

    #[test]
    fn a_row_is_whole_on_the_page_that_it_begins_on() {
        let line = |cell: usize, at: usize| {
            format!("칸 {cell}의 {at}째 말은 줄 하나보다 길어서 아래로 이어지고 끝은 {cell}-{at}")
        };
        let cells: Vec<Vec<String>> = (0..40)
            .map(|cell| (0..3 + cell % 4).map(|at| line(cell, at)).collect())
            .collect();
        let cells: Vec<Vec<&str>> = cells
            .iter()
            .map(|lines| lines.iter().map(String::as_str).collect())
            .collect();
        let cells: Vec<&[&str]> = cells.iter().map(Vec::as_slice).collect();
        let mut document = blank();
        write(&mut document, &["명단"]);
        put_table(&mut document, 0, 2, &cells, true);
        let pages = pages(&document);
        assert!(pages.len() > 2, "it is longer than a page");
        let all: String = pages.iter().map(|page| page.0.as_str()).collect();
        let lines: Vec<&str> = all.lines().filter(|line| !line.is_empty()).collect();
        let mut expected = vec!["명단"];
        expected.extend(cells.iter().copied().flatten());
        assert_eq!(lines, expected);
        assert!(pages[1].0.lines().count() > 1, "it has rows of its own");
    }

    #[test]
    fn a_page_with_the_rest_of_a_frame_shows_words() {
        let line = "틀 안의 글이 여러 쪽에 걸친다. ".repeat(4);
        let mut document = blank();
        write(&mut document, &["알림"]);
        put_table(&mut document, 0, 1, &[&[line.as_str(); 60]], true);
        let pages = pages(&document);
        assert!(pages.len() > 1, "it is longer than a page");
        assert_eq!(pages[0].0.matches("틀 안의").count(), 240);
        assert_eq!(pages[1], (String::new(), true));
    }

    /// 한글 documents put a frame around some text that way.
    #[test]
    fn what_is_written_in_a_frame_keeps_its_paragraphs() {
        let mut document = blank();
        write(&mut document, &["알림"]);
        put_table(&mut document, 0, 1, &[&["첫째 줄", "둘째 줄"]], false);
        let text = words(&document);
        assert!(text.contains("알림\n첫째 줄\n둘째 줄\n"), "{text:?}");
    }

    #[test]
    fn a_note_comes_after_the_paragraph_that_it_belongs_to() {
        let long = "하늘은 높고 바람은 시원하고 나무는 푸르다 ".repeat(150);
        let mut document = blank();
        write(&mut document, &[&long, "끝"]);
        document.insert_footnote_native(0, 0, 2).expect("a note");
        let paragraph = &document.document().sections[0].paragraphs[0];
        let is_note = |control: &Control| matches!(control, Control::Footnote(_));
        let note = paragraph.controls.iter().position(is_note);
        document
            .insert_text_in_footnote_native(0, 0, note.expect("it is there"), 0, 0, "옛말")
            .expect("written");
        assert!(document.page_count() > 1, "it is longer than a page");
        let text = words(&document);
        let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].starts_with("하늘") && lines[0].ends_with("푸르다 "));
        assert!(lines[1].contains("옛말"), "{lines:?}");
        assert_eq!(lines[2], "끝");
    }
}
