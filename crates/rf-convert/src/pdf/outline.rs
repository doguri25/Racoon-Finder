//! The bookmarks of a file.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use super::copy::Mover;
use super::open::{entry, part};
use super::target::Targets;

/// How deep bookmarks may lie, the most of a file, and the longest title in bytes.
const DEEPEST: usize = 32;
const MOST: usize = 50_000;
const LONGEST: usize = 8 * 1024;

pub(super) struct Mark {
    /// Its title, where it leads to, and how it looks.
    dict: Dictionary,
    /// Whether those below it are shown.
    open: bool,
    below: Vec<Mark>,
}

/// The bookmarks of `from` that lead somewhere, or have some below them that do.
pub(super) fn read(from: &Document, targets: &Targets) -> Vec<Mark> {
    let mut reading = Reading {
        from,
        targets,
        seen: HashSet::new(),
    };
    let root = from.catalog().ok();
    let top = root.and_then(|root| part(from, root, b"Outlines"));
    top.map_or_else(Vec::new, |top| reading.below(top, 0))
}

struct Reading<'a> {
    from: &'a Document,
    targets: &'a Targets,
    /// Those that were read: they may lead to each other in a circle.
    seen: HashSet<ObjectId>,
}

impl Reading<'_> {
    fn below(&mut self, above: &Dictionary, deep: usize) -> Vec<Mark> {
        let mut marks = Vec::new();
        let mut next = above.get(b"First").and_then(Object::as_reference);
        while let Ok(id) = next {
            if deep == DEEPEST || self.seen.len() == MOST || !self.seen.insert(id) {
                break;
            }
            let Ok(mark) = self.from.get_dictionary(id) else {
                break;
            };
            marks.extend(self.one(mark, deep));
            next = mark.get(b"Next").and_then(Object::as_reference);
        }
        marks
    }

    fn one(&mut self, mark: &Dictionary, deep: usize) -> Option<Mark> {
        let from = self.from;
        let below = self.below(mark, deep + 1);
        let title = entry(from, mark, b"Title");
        if !title.as_str().is_ok_and(|title| title.len() <= LONGEST) {
            return None;
        }
        let mut dict = dictionary! { "Title" => title.clone() };
        let action = part(from, mark, b"A");
        let action = |key: &[u8]| action.map_or(&Object::Null, |action| entry(from, action, key));
        let to = match entry(from, mark, b"Dest") {
            Object::Null => action(b"D"),
            to => to,
        };
        if let Some(place) = self.targets.place(from, to) {
            dict.set("Dest", place);
        } else if let Object::String(address, how) = action(b"URI") {
            let address = Object::String(address.clone(), *how);
            dict.set("A", dictionary! { "S" => "URI", "URI" => address });
        } else if below.is_empty() {
            return None;
        }
        for key in ["C", "F"] {
            if let Ok(look) = mark.get(key.as_bytes()) {
                dict.set(key, look.clone());
            }
        }
        let open = entry(from, mark, b"Count").as_i64();
        let open = open.is_ok_and(|count| count > 0);
        Some(Mark { dict, open, below })
    }
}

/// Makes the pages that `marks` lead to those of the new file.
pub(super) fn settle(marks: &mut [Mark], mover: &mut Mover<'_>) {
    for mark in marks {
        mover.settle_all(&mut mark.dict);
        settle(&mut mark.below, mover);
    }
}

/// Writes `marks` into `file`, and gives what holds them.
pub(super) fn write(file: &mut Document, marks: Vec<Mark>) -> ObjectId {
    let top = file.new_object_id();
    let mut dict = dictionary! { "Type" => "Outlines" };
    let count = write_below(file, &mut dict, top, marks);
    dict.set("Count", count);
    file.objects.insert(top, dict.into());
    top
}

/// Writes `marks` as those below `above`, whose dictionary is `dict`, and gives how many of them
/// show when it is open.
fn write_below(
    file: &mut Document,
    dict: &mut Dictionary,
    above: ObjectId,
    marks: Vec<Mark>,
) -> i64 {
    let places: Vec<ObjectId> = marks.iter().map(|_| file.new_object_id()).collect();
    let (Some(first), Some(last)) = (places.first(), places.last()) else {
        return 0;
    };
    dict.set("First", *first);
    dict.set("Last", *last);
    let mut count = 0;
    for (index, mark) in marks.into_iter().enumerate() {
        let mut dict = mark.dict;
        dict.set("Parent", above);
        if index > 0 {
            dict.set("Prev", places[index - 1]);
        }
        if let Some(next) = places.get(index + 1) {
            dict.set("Next", *next);
        }
        let below = write_below(file, &mut dict, places[index], mark.below);
        count += 1;
        if below > 0 {
            // Those that are hidden are counted down from nothing.
            dict.set("Count", if mark.open { below } else { -below });
            count += if mark.open { below } else { 0 };
        }
        file.objects.insert(places[index], dict.into());
    }
    count
}
