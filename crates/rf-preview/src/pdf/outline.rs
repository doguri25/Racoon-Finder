//! Where a file leads to within itself: its outline, and the links on its pages.

use std::collections::{HashMap, HashSet};

use encoding_rs::{EUC_KR, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};
use hayro::hayro_interpret::util::RectExt as _;
use hayro::hayro_syntax::Pdf;
use hayro::hayro_syntax::object::{Array, Dict, MaybeRef, Name, Object, ObjectIdentifier};
use hayro::hayro_syntax::object::{Rect, String as Bytes};
use hayro::kurbo::Point;
use serde::{Deserialize, Serialize};

use super::{size_of, upright};

/// The most headings that are read, and how deep they may lie.
const MOST_HEADINGS: usize = 10_000;
const DEEPEST: u8 = 32;
/// The most names of places a file may have, and parts of the tree they are in.
const MOST_NAMES: usize = 200_000;
/// The most links of a page.
const MOST_LINKS: usize = 10_000;
/// The longest title or address that is shown, in letters, and the most bytes that are read of all
/// titles: many headings may share a long one.
const LONGEST_TEXT: usize = 2_000;
const MOST_TITLED: usize = 16 * 1024 * 1024;

/// Where a heading or a link leads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Target {
    /// A page, by its place from zero, and how far down it, in points.
    Page { page: usize, top: Option<f32> },
    /// An address of the web, as the file has it. Nothing here opens it.
    Web(String),
}

/// A heading of the outline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Heading {
    pub title: String,
    /// How deep it lies, from zero.
    pub level: u8,
    /// Where it leads, when the file says so.
    pub to: Option<Target>,
}

/// A place on a page that leads elsewhere, in points from the page's top left corner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub to: Target,
}

/// The places of a file by what it calls them.
pub struct Places {
    pages: HashMap<ObjectIdentifier, usize>,
    named: HashMap<Vec<u8>, Target>,
}

impl Places {
    pub fn of(pdf: &Pdf) -> Places {
        let pages = pdf.pages().iter().enumerate();
        let pages = pages.filter_map(|(at, page)| Some((page.raw().obj_id()?, at)));
        let mut places = Places {
            pages: pages.collect(),
            named: HashMap::new(),
        };
        let Some(root) = root_of(pdf) else {
            return places;
        };
        // As files of before 1.2 have them.
        if let Some(old) = root.get::<Dict<'_>>(&b"Dests"[..]) {
            for key in old.keys().take(MOST_NAMES) {
                let to = old.get(key.as_ref());
                let to = to.and_then(|to| places.lead(pdf, &to));
                places
                    .named
                    .extend(to.map(|to| (key.as_ref().to_vec(), to)));
            }
        }
        let names = root.get::<Dict<'_>>(&b"Names"[..]);
        let mut left: Vec<Dict<'_>> = Vec::new();
        left.extend(names.and_then(|names| names.get(&b"Dests"[..])));
        let mut met = HashSet::new();
        while let Some(node) = left.pop() {
            if node.obj_id().is_some_and(|id| !met.insert(id)) || met.len() > MOST_NAMES {
                continue;
            }
            if let Some(kids) = node.get::<Array<'_>>(&b"Kids"[..]) {
                let room = MOST_NAMES.saturating_sub(left.len());
                left.extend(kids.filter_iter::<Dict<'_>>().take(room));
            }
            let Some(names) = node.get::<Array<'_>>(&b"Names"[..]) else {
                continue;
            };
            let mut items = names.iter::<Object<'_>>();
            while let (Some(name), Some(to)) = (items.next(), items.next()) {
                if places.named.len() >= MOST_NAMES {
                    return places;
                }
                if let (Object::String(name), Some(to)) = (name, places.lead(pdf, &to)) {
                    places.named.insert(name.as_bytes().to_vec(), to);
                }
            }
        }
        places
    }

    /// Where the destination `to` is.
    fn lead(&self, pdf: &Pdf, to: &Object<'_>) -> Option<Target> {
        match to {
            Object::Name(name) => self.named.get(name.as_ref()).cloned(),
            Object::String(name) => self.named.get(name.as_bytes()).cloned(),
            Object::Dict(dict) => match dict.get::<Object<'_>>(&b"D"[..])? {
                // Once: a dictionary in a dictionary is none.
                Object::Array(array) => self.place(pdf, &array),
                _ => None,
            },
            Object::Array(array) => self.place(pdf, array),
            _ => None,
        }
    }

    fn place(&self, pdf: &Pdf, array: &Array<'_>) -> Option<Target> {
        let page = match array.raw_iter().next()? {
            MaybeRef::Ref(to) => *self.pages.get(&ObjectIdentifier::from(to))?,
            // A page of this very file, by its number, as some programs write it.
            MaybeRef::NotRef(_) => usize::try_from(array.iter::<i32>().next()?).ok()?,
        };
        let shown = pdf.pages().get(page)?;
        let how = array.filter_iter::<Name<'_>>().next();
        let number = |at: usize| number_of(&array.iter::<Object<'_>>().nth(at)?);
        let (left, top) = match how.as_deref() {
            Some(b"XYZ") => (number(2), number(3)),
            Some(b"FitH" | b"FitBH") => (None, number(2)),
            Some(b"FitR") => (number(2), number(5)),
            _ => (None, None),
        };
        let top = top.map(|top| upright(shown) * Point::new(left.unwrap_or(0.0), top));
        let height = size_of(shown).height;
        let top = top.map(|at| points(at.y).clamp(0.0, height));
        Some(Target::Page { page, top })
    }

    /// Where the heading or the link `from` leads: by itself, or by what it does.
    fn target(&self, pdf: &Pdf, from: &Dict<'_>) -> Option<Target> {
        if let Some(to) = from.get::<Object<'_>>(&b"Dest"[..]) {
            return self.lead(pdf, &to);
        }
        let act = from.get::<Dict<'_>>(&b"A"[..])?;
        match act.get::<Name<'_>>(&b"S"[..])?.as_ref() {
            b"GoTo" => self.lead(pdf, &act.get(&b"D"[..])?),
            b"URI" => {
                let address = act.get::<Bytes<'_>>(&b"URI"[..])?;
                Some(Target::Web(text_of(address.as_bytes())))
            }
            _ => None,
        }
    }
}

fn number_of(object: &Object<'_>) -> Option<f64> {
    match object {
        Object::Number(number) => Some(number.as_f64()),
        _ => None,
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "a place on a page needs no more"
)]
pub fn points(number: f64) -> f32 {
    number as f32
}

fn root_of(pdf: &Pdf) -> Option<Dict<'_>> {
    pdf.xref().get(pdf.xref().root_id())
}

pub fn outline(pdf: &Pdf, places: &Places) -> Vec<Heading> {
    let mut headings = Vec::new();
    let first = |of: &Dict<'_>| of.get_ref(&b"First"[..]).map(ObjectIdentifier::from);
    let top = root_of(pdf).and_then(|root| root.get::<Dict<'_>>(&b"Outlines"[..]));
    let mut left: Vec<(ObjectIdentifier, u8)> = Vec::new();
    left.extend(top.as_ref().and_then(first).map(|id| (id, 0)));
    let mut met = HashSet::new();
    let mut titled = 0;
    while let Some((id, level)) = left.pop() {
        if headings.len() >= MOST_HEADINGS || titled > MOST_TITLED || !met.insert(id) {
            continue;
        }
        let Some(item) = pdf.xref().get::<Dict<'_>>(id) else {
            continue;
        };
        let title = item.get::<Bytes<'_>>(&b"Title"[..]);
        titled += title.as_ref().map_or(0, |title| title.as_bytes().len());
        let title = title.map(|title| text_of(title.as_bytes()));
        headings.push(Heading {
            title: title.unwrap_or_default(),
            level,
            to: places.target(pdf, &item),
        });
        // What lies in it comes before what comes after it.
        let next = item.get_ref(&b"Next"[..]).map(ObjectIdentifier::from);
        left.extend(next.map(|id| (id, level)));
        if level < DEEPEST {
            left.extend(first(&item).map(|id| (id, level + 1)));
        }
    }
    headings
}

pub fn links(pdf: &Pdf, places: &Places, index: usize) -> Vec<Link> {
    let Some(page) = pdf.pages().get(index) else {
        return Vec::new();
    };
    let Some(notes) = page.raw().get::<Array<'_>>(&b"Annots"[..]) else {
        return Vec::new();
    };
    let link = |note: Dict<'_>| {
        if note.get::<Name<'_>>(&b"Subtype"[..])?.as_ref() != b"Link" {
            return None;
        }
        let place = note.get::<Rect>(&b"Rect"[..])?.to_kurbo();
        let place = upright(page).transform_rect_bbox(place);
        Some(Link {
            left: points(place.x0),
            top: points(place.y0),
            right: points(place.x1),
            bottom: points(place.y1),
            to: places.target(pdf, &note)?,
        })
    };
    let notes = notes.filter_iter::<Dict<'_>>().take(MOST_LINKS);
    notes.filter_map(link).collect()
}

/// The text of a string of the file that is meant to be read, without what no line shows: its first
/// [`LONGEST_TEXT`] letters.
pub fn text_of(bytes: &[u8]) -> String {
    let text = if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        UTF_16BE.decode_without_bom_handling(rest).0
    } else if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        UTF_16LE.decode_without_bom_handling(rest).0
    } else if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        UTF_8.decode_without_bom_handling(rest).0
    } else {
        // The rules know one more way, nearly that of Windows for the west. Older programs wrote
        // what the PC they ran on wrote.
        let known = [UTF_8, EUC_KR].into_iter().find_map(|encoding| {
            encoding.decode_without_bom_handling_and_without_replacement(bytes)
        });
        known.unwrap_or_else(|| WINDOWS_1252.decode_without_bom_handling(bytes).0)
    };
    let words = text.split(|c: char| c.is_control() || c.is_whitespace());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let mut words = words.join(" ");
    if let Some((end, _)) = words.char_indices().nth(LONGEST_TEXT) {
        words.truncate(end);
    }
    words
}
