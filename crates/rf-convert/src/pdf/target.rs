//! Where links and bookmarks lead to.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::open::{entry, found, is_small, list, part};
use super::tree::Page;

/// The most names that are read of a file, and parts of the tree they are in.
const MOST: usize = 200_000;
/// A place on a page is told by no more than this: the page, how it is shown, and four numbers.
const PARTS: usize = 6;

/// The places of a file that something may lead to, once only some of its pages are left.
pub(super) struct Targets {
    names: HashMap<Vec<u8>, Object>,
    pages: Vec<Option<ObjectId>>,
    /// The pages that are left.
    taken: HashSet<ObjectId>,
}

impl Targets {
    pub fn of(from: &Document, pages: &[Page], taken: HashSet<ObjectId>) -> Targets {
        let mut names = HashMap::new();
        if let Ok(root) = from.catalog() {
            // In files of before PDF 1.2 they are names, since then texts.
            if let Some(old) = part(from, root, b"Dests") {
                let old = old.iter().take(MOST);
                names.extend(old.map(|(name, to)| (name.clone(), to.clone())));
            }
            if let Some(all) = part(from, root, b"Names") {
                names.extend(named(from, entry(from, all, b"Dests")));
            }
        }
        Targets {
            names,
            pages: pages.iter().map(|page| page.id).collect(),
            taken,
        }
    }

    /// The place that `to` tells, itself or by its name, told by its page: other files that are put
    /// together with this one may call other places so. `None` when its page is not left.
    pub fn place(&self, from: &Document, to: &Object) -> Option<Object> {
        let to = match found(from, to) {
            Object::Name(name) | Object::String(name, _) => found(from, self.names.get(name)?),
            to => to,
        };
        let to = match to {
            Object::Dictionary(dict) => entry(from, dict, b"D"),
            to => to,
        };
        // Many may lead there, so it is made sure that this is short.
        let part = |part: &Object| match part {
            Object::Array(_) => Object::Null,
            part if is_small(part) => part.clone(),
            _ => Object::Null,
        };
        let mut to: Vec<Object> = to.as_array().ok()?.iter().take(PARTS).map(part).collect();
        let page = match to.first()? {
            Object::Reference(id) => *id,
            // Some programs write the place of the page.
            Object::Integer(index) => (*self.pages.get(usize::try_from(*index).ok()?)?)?,
            _ => return None,
        };
        to[0] = Object::Reference(page);
        self.taken.contains(&page).then_some(Object::Array(to))
    }

    /// Makes `note` lead where it does without a name. `false` when it leads nowhere any more, which
    /// it does not say then.
    pub fn mend(&self, from: &mut Document, note: &mut Dictionary) -> bool {
        if let Ok(to) = note.get(b"Dest") {
            let Some(place) = self.place(from, to) else {
                note.remove(b"Dest");
                return false;
            };
            note.set("Dest", place);
        }
        let Ok(action) = note.get(b"A") else {
            return true;
        };
        let Ok((id, Object::Dictionary(action))) = from.dereference(action) else {
            return true;
        };
        if !action.get(b"S").is_ok_and(|kind| kind == &"GoTo".into()) {
            return true;
        }
        let Some(place) = self.place(from, entry(from, action, b"D")) else {
            note.remove(b"A");
            return false;
        };
        // Many notes may share an action. It is mended where it is, once for all of them.
        let action = match id {
            Some(id) => from.objects.get_mut(&id),
            None => note.get_mut(b"A").ok(),
        };
        if let Some(Object::Dictionary(action)) = action {
            action.set("D", place);
        }
        true
    }
}

/// What the tree of names `tree` holds.
pub(super) fn named(from: &Document, tree: &Object) -> Vec<(Vec<u8>, Object)> {
    let mut named = Vec::new();
    let mut seen = HashSet::new();
    let mut waiting = vec![tree];
    while let Some(part) = waiting.pop() {
        if named.len() > MOST || seen.len() > MOST {
            break;
        }
        let Ok(dict) = found(from, part).as_dict() else {
            continue;
        };
        for [name, to] in list(from, dict, b"Names").as_chunks().0 {
            if let Ok(name) = found(from, name).as_str() {
                named.push((name.to_vec(), to.clone()));
            }
        }
        // One that is in itself comes once. Some are written into the one above them.
        let kids = list(from, dict, b"Kids").iter().rev();
        let new = |kid: &&Object| kid.as_reference().map_or(true, |id| seen.insert(id));
        waiting.extend(kids.filter(new));
    }
    named
}

/// `name` with a number, for one that is there already. It may be of two bytes a letter.
pub(super) fn numbered(name: &[u8], number: usize) -> Vec<u8> {
    let more = format!("_{number}");
    let mut name = name.to_vec();
    if name.starts_with(b"\xfe\xff") {
        name.extend(more.encode_utf16().flat_map(u16::to_be_bytes));
    } else {
        name.extend(more.bytes());
    }
    name
}

/// Names of which there may be only one each, with the last number that each was given.
pub(super) type Names = HashMap<Vec<u8>, usize>;

/// `name`, or with the first number that makes it one that is not in `known`, where it is then.
pub(super) fn unique(known: &mut Names, name: &[u8]) -> Vec<u8> {
    let mut number = known.get(name).copied().unwrap_or(1);
    let mut free = name.to_vec();
    while known.contains_key(&free) {
        number += 1;
        free = numbered(name, number);
    }
    known.insert(free.clone(), 1);
    // The next one of that name does not begin to count anew.
    known.insert(name.to_vec(), number);
    free
}
