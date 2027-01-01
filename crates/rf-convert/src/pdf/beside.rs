//! What a file has beside what its pages show: notes, what was filled in, and what it says of itself.

use lopdf::{Dictionary, Document, Object, decode_text_string};

use super::layers::Layers;
use super::open::{entry, list, loaded, part};
use super::scan;
use crate::NotMade;
use crate::text::{Gathered, Part, Place};

/// What is written on a page itself.
const ON_PAGE: &[u8] = b"FreeText";
/// What of a page is no note of somebody, though it may say something: a link, a field that somebody fills
/// in, and text that the page shows.
const NO_NOTES: [&[u8]; 6] = [
    b"Link",
    b"Widget",
    ON_PAGE,
    b"Movie",
    b"PrinterMark",
    b"TrapNet",
];
pub(super) struct Beside {
    pictures: usize,
    notes: String,
    /// What was filled in, or written on a page. A page shows it, unless nobody has drawn it there or it is
    /// hidden.
    pub values: Vec<String>,
    said: String,
    has_files: bool,
    /// Those that the file does not show.
    pub layers: Option<Layers>,
}

impl Beside {
    /// What the file in `bytes` has.
    pub fn of(bytes: &[u8]) -> Result<Beside, NotMade> {
        let document = loaded(bytes, None, false)?;
        let mut beside = Beside {
            pictures: scan::count(&document),
            notes: String::new(),
            values: Vec::new(),
            said: String::new(),
            has_files: names_files(&document),
            layers: None,
        };
        for object in document.objects.values() {
            if let Object::Stream(data) = object {
                beside.has_files |= data.dict.has_type(b"EmbeddedFile");
            }
            let Ok(dict) = object.as_dict() else {
                continue;
            };
            beside.take(&document, dict);
            // One may stand in the list of its page itself.
            for note in list(&document, dict, b"Annots") {
                if let Object::Dictionary(note) = note {
                    beside.take(&document, note);
                }
            }
        }
        if let Some(said) = part(&document, &document.trailer, b"Info") {
            for (key, value) in said {
                if !is_of_programs(key)
                    && let Some(text) = text_of(&document, value)
                {
                    add(&mut beside.said, &text);
                }
            }
        }
        beside.layers = Layers::of(document);
        Ok(beside)
    }

    fn take(&mut self, document: &Document, dict: &Dictionary) {
        let kind = entry(document, dict, b"Subtype").as_name().ok();
        self.has_files |= dict.has(b"EF") || kind == Some(b"FileAttachment");
        if let Some(kind) = kind
            && dict.has(b"Rect")
            && !NO_NOTES.contains(&kind)
            && let Ok(note) = dict.get(b"Contents")
            && let Some(text) = text_of(document, note)
        {
            add(&mut self.notes, &text);
        }
        let value = if kind == Some(ON_PAGE) {
            dict.get(b"Contents")
        } else if dict.has(b"FT") || dict.has(b"T") {
            dict.get(b"V")
        } else {
            return;
        };
        if let Ok(value) = value
            && let Some(text) = text_of(document, value)
        {
            self.values.push(text);
        }
    }

    /// Keeps it. `on_pages` is what the pages show, without blanks.
    pub fn put(self, on_pages: &str, gathered: &mut Gathered) {
        let mut hidden = String::new();
        for value in self.values {
            let letters = value.chars().filter(|letter| !letter.is_whitespace());
            let letters: String = letters.collect();
            if !on_pages.contains(&letters) {
                add(&mut hidden, &value);
            }
        }
        gathered.add_pictures(self.pictures);
        gathered.put(Place::Comment, false, &self.notes);
        gathered.put(Place::HiddenText, true, &hidden);
        gathered.put(Place::Properties, true, &self.said);
        if self.has_files {
            gathered.not_read(Part::Embedded);
        }
    }
}

/// Whether the list of the files in `document` has any. What tells of one may stand in the list itself.
fn names_files(document: &Document) -> bool {
    let root = document.catalog().ok();
    let names = root.and_then(|root| part(document, root, b"Names"));
    let files = names.and_then(|names| part(document, names, b"EmbeddedFiles"));
    files.is_some_and(|files| {
        let has = |key| !list(document, files, key).is_empty();
        has(b"Names") || has(b"Kids")
    })
}

/// Whether what a file says under `key` is a day or a program, and nothing that somebody wrote.
fn is_of_programs(key: &[u8]) -> bool {
    const THOSE: [&[u8]; 5] = [
        b"CreationDate",
        b"ModDate",
        b"Producer",
        b"Creator",
        b"Trapped",
    ];
    THOSE.contains(&key)
}

fn add(to: &mut String, text: &str) {
    to.push_str(text);
    to.push('\n');
}

/// The text that `object` is, or points at; `None` for nothing.
fn text_of(document: &Document, object: &Object) -> Option<String> {
    let (_, object) = document.dereference(object).ok()?;
    let text = decode_text_string(object).ok()?;
    let text = text.replace('\r', "\n");
    (!text.trim().is_empty()).then_some(text)
}
