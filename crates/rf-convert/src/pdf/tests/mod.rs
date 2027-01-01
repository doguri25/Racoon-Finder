//! What is made of PDF files.

#[path = "../../../../rf-preview/tests/pdf/make.rs"]
pub(crate) mod make;

mod books;
mod hostile;
mod locks;
mod sizes;
mod words;

use std::fmt::Write as _;
use std::sync::Arc;

use lopdf::{Dictionary, Document, Object, ObjectId};
use make::Make;
use rf_preview::pdf::Target;

use crate::whole::trial::{self, Trial, password};
use crate::work::Work;
use crate::{Kind, Made, NotMade, What};

const RC4: &[u8] = include_bytes!("../../../../rf-preview/tests/pdf/rc4.pdf");
const AES128: &[u8] = include_bytes!("../../../../rf-preview/tests/pdf/aes128.pdf");
/// Its password is `열쇠 1`.
const AES256: &[u8] = include_bytes!("../../../../rf-preview/tests/pdf/aes256.pdf");
/// It opens without a password, but is locked against changes.
const OWNER: &[u8] = include_bytes!("../../../../rf-preview/tests/pdf/owner.pdf");

/// What is made of `work`, whichever file is to blame when that is nothing.
fn task(work: &mut Work<'_>) -> Result<Vec<Made>, NotMade> {
    super::make(work, &mut 0)
}

fn ask(what: &What, sources: &[(&str, &[u8])], key: Option<&str>) -> Result<Trial, NotMade> {
    trial::ask(task, what, Kind::Pdf, sources, key)
}

fn made(what: &What, sources: &[(&str, &[u8])], key: Option<&str>) -> Trial {
    ask(what, sources, key).unwrap_or_else(|why| panic!("{what:?}: {why:?}"))
}

fn picked(file: &[u8], pages: &str) -> Vec<u8> {
    made(&What::Pick(pages.to_owned()), &[("a.pdf", file)], None).only()
}

/// What each page of `file` says.
fn said(file: &[u8], key: Option<&str>) -> Vec<String> {
    let file = Arc::new(file.to_vec());
    let document = rf_preview::pdf::read(file, key.map(password).as_ref());
    let document = document.unwrap_or_else(|why| panic!("it does not open: {why:?}"));
    let mut painter = document.painter();
    let text = |page| {
        let words = painter.words(page).expect("its words");
        words.text(0..words.len())
    };
    (0..document.pages().len()).map(text).collect()
}

/// A file whose pages say what `pages` does.
fn file_of(pages: &[&str]) -> Vec<u8> {
    file_with(pages, |_, _| {})
}

/// The same with what `more` adds, which is given the numbers of the pages.
fn file_with(pages: &[&str], more: impl FnOnce(&mut Make, &[usize])) -> Vec<u8> {
    let mut make = Make::new();
    let (font, write) = make.font(&pages.concat(), false);
    let fonts = format!("/Font << /F {font} 0 R >>");
    let mut numbers = Vec::new();
    for text in pages {
        let content = format!("BT /F 10 Tf 50 700 Td {} Tj ET", write(text));
        numbers.push(make.page(&content, &fonts, ""));
    }
    more(&mut make, &numbers);
    make.done().to_vec()
}

/// Adds to what the dictionary with the number `object` says.
fn add(make: &mut Make, object: usize, more: &str) {
    let body = &mut make.objects[object - 1];
    let end = body.len() - b">>".len();
    body.truncate(end);
    body.extend(format!("{more} >>").bytes());
}

fn loaded(file: &[u8]) -> Document {
    Document::load_mem(file).expect("it is whole")
}

/// The pages of `document` as they are in its file.
fn leaves(document: &Document) -> Vec<ObjectId> {
    document.page_iter().collect()
}

/// What `keys` lead to from `dict`, one after the other.
fn at<'a>(document: &'a Document, dict: &'a Dictionary, keys: &[&str]) -> &'a Object {
    let (last, before) = keys.split_last().expect("a key");
    let mut dict = dict;
    for key in before {
        dict = dict_of(document, dict.get(key.as_bytes()).expect(key));
    }
    let found = dict.get(last.as_bytes()).expect(last);
    document.dereference(found).expect("it is there").1
}

fn dict_of<'a>(document: &'a Document, object: &'a Object) -> &'a Dictionary {
    let found = document.dereference(object).expect("it is there").1;
    let stream = found.as_stream().map(|stream| &stream.dict);
    found.as_dict().or(stream).expect("a dictionary")
}

/// The annotations of the page `index`.
fn notes(document: &Document, index: usize) -> Vec<&Dictionary> {
    let page = document.get_dictionary(leaves(document)[index]);
    let Ok(notes) = page.expect("a page").get(b"Annots") else {
        return Vec::new();
    };
    let notes = document.dereference(notes).expect("they are there").1;
    let notes = notes.as_array().expect("a list");
    notes.iter().map(|note| dict_of(document, note)).collect()
}

/// The titles of the bookmarks, those below others further in, each with the page it leads to.
fn marks(file: &[u8]) -> String {
    let document = rf_preview::pdf::read(Arc::new(file.to_vec()), None).expect("it opens");
    let mut all = String::new();
    for mark in document.outline() {
        let _ = write!(all, "{}{}", "  ".repeat(mark.level.into()), mark.title);
        if let Some(Target::Page { page, .. }) = mark.to {
            let _ = write!(all, " {page}");
        }
        all.push('\n');
    }
    all
}
