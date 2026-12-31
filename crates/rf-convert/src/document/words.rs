//! What is written in a 한글 document: a line for each paragraph, and one for each row of a table.
//!
//! `rhwp` tells the text of a page as the page shows it, a line for each line on the paper. A sentence
//! that is to be searched, or written into another document, has no breaks where the paper ended.

use std::collections::BTreeMap;

use rhwp::renderer::composer::pua_to_text_surface;
use rhwp::renderer::layout::CellContext;
use rhwp::renderer::render_tree::{RenderNode, RenderNodeType, TextRunNode};

/// The most empty columns that are kept between two cells. No table on paper has as many, and a file
/// may say any number.
const COLUMNS: u16 = 250;

/// The text of a document, of which the pages come one after another ([`Words::page`]).
#[derive(Default)]
pub(super) struct Words {
    text: String,
    /// A line has begun, and has not ended.
    open: bool,
    /// The paragraph of that line, once it is known: a picture of a formula does not say all of it.
    whose: Option<Paragraph>,
    /// The notes at the feet of the pages, until the paragraph that is open ends.
    notes: String,
}

#[derive(PartialEq)]
struct Paragraph {
    section: Option<usize>,
    index: Option<usize>,
    cell: Option<CellContext>,
}

impl Words {
    pub fn page(&mut self, page: &RenderNode) {
        for part in &page.children {
            self.take(part);
        }
    }

    pub fn finish(mut self) -> String {
        self.end();
        self.text
    }

    fn take(&mut self, node: &RenderNode) {
        match &node.node_type {
            // They are the same on every page.
            RenderNodeType::Header | RenderNodeType::Footer | RenderNodeType::MasterPage => return,
            RenderNodeType::FootnoteArea => {
                self.notes.push_str(&of(node));
                if !self.open {
                    self.end();
                }
                return;
            }
            RenderNodeType::Table(_) => return self.table(node),
            RenderNodeType::TextRun(run) => self.run(run),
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
    }

    /// Cells with a line each stand beside each other, with tabs between them, as a workbook takes them.
    /// In 한글 a table is also a frame around some text: there the cells come one after another.
    fn table(&mut self, table: &RenderNode) {
        self.end();
        let mut rows: BTreeMap<u16, BTreeMap<u16, String>> = BTreeMap::new();
        for part in &table.children {
            if let RenderNodeType::TableCell(cell) = &part.node_type {
                let row = rows.entry(cell.row).or_default();
                row.entry(cell.col).or_default().push_str(&of(part));
            }
        }
        for row in rows.values().filter(|row| has_words(row)) {
            if row.values().all(|cell| cell.trim_end().lines().count() < 2) {
                let mut column = 0;
                for (at, cell) in row {
                    for _ in 0..(at - column).min(COLUMNS) {
                        self.text.push('\t');
                    }
                    column = *at;
                    self.text.push_str(cell.trim_end());
                }
                self.text.push('\n');
            } else {
                for cell in row.values() {
                    self.text.push_str(cell);
                }
            }
        }
        // The title of the table, for one.
        for part in &table.children {
            if !matches!(part.node_type, RenderNodeType::TableCell(_)) {
                self.take(part);
            }
        }
    }
}

/// What is written in `node` alone.
fn of(node: &RenderNode) -> String {
    let mut words = Words::default();
    words.page(node);
    words.finish()
}

fn has_words(row: &BTreeMap<u16, String>) -> bool {
    row.values().any(|cell| !cell.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use rhwp::DocumentCore;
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

    /// Puts a table at the end of the paragraph `at`, with `cells`, each of some paragraphs.
    fn put_table(document: &mut DocumentCore, at: usize, columns: u16, cells: &[&[&str]]) {
        let end = document.document().sections[0].paragraphs[at]
            .text
            .chars()
            .count();
        let rows = u16::try_from(cells.len()).expect("few") / columns;
        document
            .create_table_native(0, at, end, rows, columns)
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
        );
        let text = words(&document);
        assert!(
            text.contains("회비\n이름\t달\t낸 돈\n하늘\t\t3,000\n"),
            "{text:?}"
        );
    }

    /// 한글 documents put a frame around some text that way.
    #[test]
    fn what_is_written_in_a_frame_keeps_its_paragraphs() {
        let mut document = blank();
        write(&mut document, &["알림"]);
        put_table(&mut document, 0, 1, &[&["첫째 줄", "둘째 줄"]]);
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
