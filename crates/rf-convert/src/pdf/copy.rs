//! Taking objects from one file into another, with all that they need and nothing else.

use std::collections::HashMap;

use lopdf::{Dictionary, Document, Object, ObjectId};
use rf_vfs::CancelToken;

use crate::NotMade;

/// How many objects are taken between two looks whether the task goes on.
const OFTEN: usize = 256;

/// The way of the objects of one file into another. They are moved, not copied: most of a file are its
/// pictures, and there is no room for them twice.
pub(super) struct Mover<'a> {
    pub from: Document,
    pub into: &'a mut Document,
    /// The numbers they have got; none for what stays behind.
    places: HashMap<ObjectId, Option<ObjectId>>,
    /// What goes before them for now: a page that comes a second time has notes of its own.
    again: HashMap<ObjectId, ObjectId>,
    /// Those that have a number and are still to be moved: their old number and the new one.
    waiting: Vec<(ObjectId, ObjectId)>,
    /// Whether the parts that hold the file together go along: its root and its lists of pages.
    all: bool,
}

impl<'a> Mover<'a> {
    /// Takes what pages need, and nothing that is about the file as a whole.
    pub fn new(from: Document, into: &'a mut Document) -> Mover<'a> {
        Mover {
            from,
            into,
            places: HashMap::new(),
            again: HashMap::new(),
            waiting: Vec::new(),
            all: false,
        }
    }

    /// A number in the new file for what is put there otherwise.
    pub fn free(&mut self) -> ObjectId {
        self.into.new_object_id()
    }

    /// Says that what was `old` is `new`, which is put there otherwise, or that it stays behind.
    pub fn set(&mut self, old: ObjectId, new: Option<ObjectId>) {
        self.places.insert(old, new);
    }

    /// Says that what was one of `new` is the other one of it, until this is called again.
    pub fn set_again(&mut self, new: HashMap<ObjectId, ObjectId>) {
        self.again = new;
    }

    /// The number that `old` gets in the new file, where it is moved with all that it points at.
    pub fn place(&mut self, old: ObjectId) -> Option<ObjectId> {
        if let Some(place) = self.again.get(&old) {
            return Some(*place);
        }
        if let Some(place) = self.places.get(&old) {
            return *place;
        }
        let object = self.from.objects.get(&old);
        let goes = object.is_some_and(|object| self.all || !is_about_all(object));
        let place = goes.then(|| self.into.new_object_id());
        self.places.insert(old, place);
        if let Some(new) = place {
            self.waiting.push((old, new));
        }
        place
    }

    /// Makes what `object` points at that of the new file.
    pub fn settle(&mut self, object: &mut Object) {
        match object {
            Object::Reference(id) => {
                *object = self.place(*id).map_or(Object::Null, Object::Reference);
            }
            Object::Array(list) => list.iter_mut().for_each(|object| self.settle(object)),
            Object::Dictionary(dict) => self.settle_all(dict),
            Object::Stream(stream) => {
                self.settle_all(&mut stream.dict);
                // It may be an object of its own, which nothing needs then.
                let length = i64::try_from(stream.content.len()).unwrap_or(i64::MAX);
                stream.dict.set("Length", length);
            }
            _ => {}
        }
    }

    pub fn settle_all(&mut self, dict: &mut Dictionary) {
        dict.iter_mut().for_each(|(_, object)| self.settle(object));
    }

    /// Puts `object`, which has what it points at from the old file, into the new one as `id`.
    pub fn put(&mut self, id: ObjectId, object: impl Into<Object>) {
        let mut object = object.into();
        self.settle(&mut object);
        self.into.objects.insert(id, object);
    }

    /// Moves all that has got a number.
    pub fn run(&mut self, cancel: &CancelToken) -> Result<(), NotMade> {
        let mut moved = 0;
        while let Some((old, new)) = self.waiting.pop() {
            if let Some(object) = self.from.objects.remove(&old) {
                self.put(new, object);
            }
            moved += 1;
            if moved % OFTEN == 0 && cancel.is_cancelled() {
                return Err(NotMade::Cancelled);
            }
        }
        Ok(())
    }
}

/// Whether `object` is about the file, or the order of its pages, and not about what one shows.
fn is_about_all(object: &Object) -> bool {
    let Ok(name) = object.as_dict().and_then(|dict| dict.get_type()) else {
        return false;
    };
    matches!(
        name,
        b"Page" | b"Pages" | b"Catalog" | b"StructTreeRoot" | b"StructElem"
    )
}

/// `from` without what nothing in it needs, all of it numbered anew.
pub(super) fn whole(from: Document, cancel: &CancelToken) -> Result<Document, NotMade> {
    let mut into = Document::with_version(from.version.clone());
    let trailer = from.trailer.clone();
    let mut mover = Mover::new(from, &mut into);
    mover.all = true;
    for key in ["Root", "Info", "ID"] {
        if let Ok(value) = trailer.get(key.as_bytes()) {
            let mut value = value.clone();
            mover.settle(&mut value);
            mover.into.trailer.set(key, value);
        }
    }
    mover.run(cancel)?;
    Ok(into)
}
