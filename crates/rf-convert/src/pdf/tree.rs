//! The pages of a file. They lie in lists, which lie in lists.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::open::{entry, found, shared};
use crate::NotMade;

/// How deep the lists may lie in each other, and the most pages of a file.
const DEEPEST: usize = 100;
const MOST: usize = 200_000;
/// What a page has of the lists it is in, when it does not say it itself.
const HANDED_DOWN: [&[u8]; 4] = [b"Resources", b"MediaBox", b"CropBox", b"Rotate"];

pub(super) struct Page {
    /// Its number in the file, which a page that is written into its list has not.
    pub id: Option<ObjectId>,
    /// What it says, with what those above it say for it.
    pub dict: Dictionary,
}

/// A list at work: what is still to come of it, and what it hands down.
struct List {
    kids: std::vec::IntoIter<Object>,
    down: Dictionary,
}

/// The pages of `document` in their order, which is the one that `rf_preview::pdf` shows them in: one
/// that is listed twice counts once. A list that is in itself, or as deep as no program makes them,
/// is [`NotMade::Broken`], and so is a file that lacks one of its pages or what is on it.
pub(super) fn pages(document: &mut Document) -> Result<Vec<Page>, NotMade> {
    let root = document.catalog().map_err(|_| NotMade::Broken)?;
    let top = root.get(b"Pages").and_then(Object::as_reference);
    let top = top.map_err(|_| NotMade::Broken)?;
    let mut lists = vec![listed(document, top, &Dictionary::new())?];
    let mut seen = HashSet::from([top]);
    let mut pages = Vec::new();
    loop {
        let deep = lists.len();
        let Some(list) = lists.last_mut() else {
            break;
        };
        let Some(kid) = list.kids.next() else {
            lists.pop();
            continue;
        };
        let Ok(dict) = found(document, &kid).as_dict() else {
            if matches!(kid, Object::Reference(_)) && document.dereference(&kid).is_err() {
                return Err(NotMade::Broken);
            }
            continue;
        };
        let id = kid.as_reference().ok();
        let is_list = dict.has_type(b"Pages");
        if id.is_some_and(|id| !seen.insert(id)) {
            if is_list {
                return Err(NotMade::Broken);
            }
            continue;
        }
        match id {
            Some(id) if is_list => {
                if deep == DEEPEST {
                    return Err(NotMade::Broken);
                }
                let list = listed(document, id, &list.down)?;
                lists.push(list);
            }
            _ => {
                if !is_all_there(document, dict) {
                    return Err(NotMade::Broken);
                }
                let mut dict = dict.clone();
                hand_down(&list.down, &mut dict);
                pages.push(Page { id, dict });
            }
        }
        if pages.len() > MOST {
            return Err(NotMade::TooLarge);
        }
    }
    if pages.is_empty() {
        return Err(NotMade::Broken);
    }
    Ok(pages)
}

/// Whether all that `page` shows can be read. It may say that it shows nothing.
fn is_all_there(document: &Document, page: &Dictionary) -> bool {
    let is_there = |part: &Object| match document.dereference(part) {
        Ok((_, Object::Stream(stream))) => {
            let length = entry(document, &stream.dict, b"Length").as_i64();
            !stream.content.is_empty() || length.is_ok_and(|length| length == 0)
        }
        Ok(_) => true,
        Err(_) => false,
    };
    let Ok(content) = page.get(b"Contents") else {
        return true;
    };
    match found(document, content) {
        Object::Array(parts) => parts.iter().all(is_there),
        _ => is_there(content),
    }
}

/// The list with the number `id`, which lies in one that hands `down`.
fn listed(document: &mut Document, id: ObjectId, down: &Dictionary) -> Result<List, NotMade> {
    let list = document.get_dictionary(id).map_err(|_| NotMade::Broken)?;
    let kids = entry(document, list, b"Kids").as_array().cloned();
    let kids = kids.unwrap_or_default().into_iter();
    let mut own = Dictionary::new();
    for key in HANDED_DOWN {
        if let Some(value) = shared(document, id, key) {
            own.set(key, value);
        }
    }
    hand_down(down, &mut own);
    Ok(List { kids, down: own })
}

fn hand_down(from: &Dictionary, to: &mut Dictionary) {
    for (key, value) in from {
        if !to.has(key) {
            to.set(key.clone(), value.clone());
        }
    }
}
