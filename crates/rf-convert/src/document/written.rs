//! What is written in a 한글 document, as the file has it: every paragraph, in the order of the file, and
//! beside them what stands at the top and the foot of pages, in notes, and where nobody sees it.
//!
//! [`words`](super::words) tells what its pages show. To lay those out takes long, and they show neither
//! what somebody said to a word nor what is written in a comment that is hidden.

use std::collections::HashMap;

use rf_vfs::CancelToken;
use rhwp::model::control::{AutoNumberType, Control, Field};
use rhwp::model::document::{Document, RawRecord, Section};
use rhwp::model::paragraph::Paragraph;
use rhwp::model::shape::{Caption, ShapeObject, TextBox};
use rhwp::model::table::Table;
use rhwp::parser::body_text::parse_paragraph_list;
use rhwp::parser::record::Record;
use rhwp::parser::tags::{HWPTAG_LIST_HEADER, HWPTAG_MEMO_LIST};
use rhwp::renderer::composer::pua_to_text_surface;

use super::words::{Rows, table};
use crate::NotMade;
use crate::text::Part;

/// The words of a document, by where they stand.
#[derive(Default)]
pub(super) struct Written {
    /// A line for each paragraph, and one for each row of a table.
    pub body: String,
    /// At the top and the foot of pages, and the notes at the foot.
    pub heads: String,
    /// The notes at the end, which pages show among the text.
    pub end_notes: String,
    pub comments: String,
    pub hidden: String,
    pub pictures: usize,
    pub not_read: Vec<Part>,
    /// A part of it could not be read.
    pub is_partial: bool,
    /// The numbers of what somebody said to a word, as far as it is in `comments`, and how many have each.
    said: HashMap<u32, usize>,
}

/// What is written in `document`.
pub(super) fn of(document: &Document, cancel: &CancelToken) -> Result<Written, NotMade> {
    let mut written = Written::default();
    let mut body = String::new();
    for section in &document.sections {
        written.is_partial |= is_lost(section);
        for paragraph in &section.paragraphs {
            if cancel.is_cancelled() {
                return Err(NotMade::Cancelled);
            }
            written.paragraph(paragraph, &mut body);
        }
        for master in &section.section_def.master_pages {
            let heads = written.all(&master.paragraphs);
            written.heads.push_str(&heads);
        }
    }
    written.body = body;
    for section in &document.sections {
        let tail = section.trailing_lists.as_ref();
        for (number, paragraphs) in tail.map_or_else(Vec::new, |tail| said_in(&tail.records)) {
            match written.said.get_mut(&number) {
                Some(read) if *read > 0 => *read -= 1,
                _ => written.beside(&paragraphs, |it| &mut it.hidden),
            }
        }
    }
    Ok(written)
}

/// What somebody said to words, with the number that leads there from these, as `records` at the end of a
/// section have it. Nothing leads there from what is not shown.
fn said_in(records: &[RawRecord]) -> Vec<(u32, Vec<Paragraph>)> {
    let begins = |at: usize| {
        let next = records.get(at + 1);
        records[at].level == 1
            && records[at].tag_id == HWPTAG_MEMO_LIST
            && next.is_some_and(|next| next.level == 1 && next.tag_id == HWPTAG_LIST_HEADER)
    };
    let ends = |record: &RawRecord| {
        record.level == 1 && matches!(record.tag_id, HWPTAG_MEMO_LIST | HWPTAG_LIST_HEADER)
    };
    let mut all = Vec::new();
    for at in (0..records.len()).filter(|at| begins(*at)) {
        let Some(number) = records[at].data.first_chunk::<4>() else {
            continue;
        };
        let inside = records[at + 2..].iter().take_while(|record| !ends(record));
        let inside: Vec<Record> = inside
            .map(|record| Record {
                tag_id: record.tag_id,
                level: record.level,
                size: u32::try_from(record.data.len()).unwrap_or(u32::MAX),
                data: record.data.clone(),
            })
            .collect();
        all.push((u32::from_le_bytes(*number), parse_paragraph_list(&inside)));
    }
    all
}

/// The number of what somebody said to the words that `field` is about.
fn number_of(field: &Field) -> u32 {
    if field.memo_index != 0 {
        return field.memo_index;
    }
    let number = field.command.split('/').nth(2);
    number.and_then(|number| number.parse().ok()).unwrap_or(0)
}

/// What is in the table of `document` that stands at `place`: a section, a paragraph, and how many of what is
/// in that stand before it. `None` when there is none.
pub(super) fn rows(document: &Document, place: [usize; 3]) -> Option<Rows> {
    let [section, paragraph, control] = place;
    let paragraph = document.sections.get(section)?.paragraphs.get(paragraph)?;
    match paragraph.controls.get(control)? {
        Control::Table(table) => Some(Written::default().rows(table)),
        _ => None,
    }
}

/// Whether nothing is there of `section`, as when what is in it could not be read: one has a paragraph at
/// least.
fn is_lost(section: &Section) -> bool {
    section.paragraphs.is_empty() && section.raw_stream.as_deref().is_none_or(<[u8]>::is_empty)
}

impl Written {
    fn all(&mut self, paragraphs: &[Paragraph]) -> String {
        let mut text = String::new();
        for paragraph in paragraphs {
            self.paragraph(paragraph, &mut text);
        }
        text
    }

    /// Adds a line for `paragraph` to `text`, and after it what is in the boxes that are in it.
    fn paragraph(&mut self, paragraph: &Paragraph, text: &mut String) {
        let places = paragraph.control_text_positions();
        let mut controls = places.into_iter().zip(&paragraph.controls).peekable();
        let begin = text.len();
        let mut line = String::new();
        let mut after = String::new();
        // A number stands in the place of a letter.
        let mut is_number = false;
        for (at, letter) in paragraph.text.chars().enumerate() {
            while let Some((_, control)) = controls.next_if(|(place, _)| *place <= at) {
                is_number |= self.control(control, text, &mut line, &mut after);
            }
            let is_place = std::mem::take(&mut is_number) && letter.is_whitespace();
            let is_kept = !is_place && (letter == '\n' || letter == '\t' || !letter.is_control());
            if is_kept {
                line.push(letter);
            }
        }
        for (_, control) in controls {
            self.control(control, text, &mut line, &mut after);
        }
        // One that only holds a table is not a line with nothing on it.
        if !line.is_empty() || (text.len() == begin && after.is_empty()) {
            text.push_str(&pua_to_text_surface(&line));
            text.push('\n');
        }
        text.push_str(&after);
    }

    /// Takes what stands in a paragraph: among its words, in the `line`; between two of them, in `text`;
    /// or after it. Tells whether it is a number, which has a letter in its place.
    fn control(
        &mut self,
        control: &Control,
        text: &mut String,
        line: &mut String,
        after: &mut String,
    ) -> bool {
        match control {
            Control::Table(table) => {
                if !line.is_empty() {
                    text.push_str(&pua_to_text_surface(line));
                    text.push('\n');
                    line.clear();
                }
                text.push_str(&self.table(table));
            }
            Control::Shape(shape) => self.shape(shape, after),
            Control::Picture(picture) => {
                self.pictures += 1;
                self.caption(picture.caption.as_ref(), after);
            }
            Control::Header(head) => self.beside(&head.paragraphs, |it| &mut it.heads),
            Control::Footer(foot) => self.beside(&foot.paragraphs, |it| &mut it.heads),
            Control::Footnote(note) => self.beside(&note.paragraphs, |it| &mut it.heads),
            Control::Endnote(note) => self.beside(&note.paragraphs, |it| &mut it.end_notes),
            Control::HiddenComment(note) => self.beside(&note.paragraphs, |it| &mut it.hidden),
            Control::Field(field) if !field.memo_paragraphs.is_empty() => {
                *self.said.entry(number_of(field)).or_default() += 1;
                self.beside(&field.memo_paragraphs, |it| &mut it.comments);
            }
            Control::AutoNumber(number) => {
                let is_told = matches!(
                    number.number_type,
                    AutoNumberType::Picture | AutoNumberType::Table | AutoNumberType::Equation
                );
                if is_told && number.assigned_number > 0 {
                    line.push_str(&number.assigned_number.to_string());
                    return true;
                }
            }
            Control::Ruby(ruby) => {
                line.push_str(&ruby.main_text);
                line.push_str(&ruby.ruby_text);
            }
            Control::CharOverlap(overlap) => line.extend(&overlap.chars),
            Control::Equation(formula) => line.push_str(formula.script.trim()),
            Control::Form(form) if form.text.is_empty() => line.push_str(&form.caption),
            Control::Form(form) => line.push_str(&form.text),
            Control::Hyperlink(link) => line.push_str(&link.text),
            Control::IndexMark(mark) => {
                for key in [&mark.first_key, &mark.second_key] {
                    if !key.is_empty() {
                        self.hidden.push_str(key);
                        self.hidden.push('\n');
                    }
                }
            }
            _ => {}
        }
        false
    }

    /// Adds `paragraphs` to what `place` tells.
    fn beside(&mut self, paragraphs: &[Paragraph], place: impl Fn(&mut Written) -> &mut String) {
        let text = self.all(paragraphs);
        place(self).push_str(&text);
    }

    fn rows(&mut self, of: &Table) -> Rows {
        let mut rows = Rows::new();
        for cell in &of.cells {
            let text = self.all(&cell.paragraphs);
            let row = rows.entry(cell.row).or_default();
            row.entry(cell.col).or_default().push_str(&text);
        }
        rows
    }

    fn table(&mut self, of: &Table) -> String {
        let mut text = table(&self.rows(of));
        self.caption(of.caption.as_ref(), &mut text);
        text
    }

    fn shape(&mut self, shape: &ShapeObject, text: &mut String) {
        let caption = match shape {
            ShapeObject::Group(group) => {
                for child in &group.children {
                    self.shape(child, text);
                }
                group.caption.as_ref()
            }
            ShapeObject::Picture(picture) => {
                self.pictures += 1;
                picture.caption.as_ref()
            }
            ShapeObject::Chart(chart) => {
                self.leave(Part::Chart);
                text.extend(chart.title.iter().flat_map(|title| [title, "\n"]));
                chart.caption.as_ref()
            }
            ShapeObject::Ole(file) => {
                let is_chart = file.chart_id_ref.is_some();
                self.leave(if is_chart {
                    Part::Chart
                } else {
                    Part::Embedded
                });
                file.caption.as_ref()
            }
            _ => None,
        };
        self.caption(caption, text);
        if let Some(drawing) = shape.drawing() {
            self.text_box(drawing.text_box.as_ref(), text);
            self.caption(drawing.caption.as_ref(), text);
        }
    }

    fn text_box(&mut self, of: Option<&TextBox>, text: &mut String) {
        if let Some(of) = of {
            text.push_str(&self.all(&of.paragraphs));
        }
    }

    fn caption(&mut self, caption: Option<&Caption>, text: &mut String) {
        if let Some(caption) = caption {
            text.push_str(&self.all(&caption.paragraphs));
        }
    }

    fn leave(&mut self, part: Part) {
        if !self.not_read.contains(&part) {
            self.not_read.push(part);
        }
    }
}
