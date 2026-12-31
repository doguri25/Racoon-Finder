//! Files put together of pages of others.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};
use rf_vfs::CancelToken;

use super::copy::Mover;
use super::form::{Fields, Form};
use super::open::{entry, list, part};
use super::outline::{self, Mark};
use super::target::{Names, Targets, named, unique};
use super::tree::Page;
use crate::NotMade;

/// The most pages of a file that is made.
const MOST: usize = 200_000;
/// What a page says of the file it was in: what it is beside others there, and its part of what that
/// says about its structure.
const LEFT: [&[u8]; 5] = [
    b"Parent",
    b"StructParents",
    b"B",
    b"SeparationInfo",
    b"Tabs",
];
/// What the root of a file says that is true of any of its pages, and what is true of a file that
/// has pages of no other.
const OF_PAGES: [&[u8]; 2] = [b"Lang", b"ViewerPreferences"];
const OF_ONE: [&[u8]; 2] = [b"Metadata", b"OutputIntents"];

/// A file in the making.
pub(super) struct Book {
    file: Document,
    /// The number of the list of its pages.
    list: ObjectId,
    pages: Vec<Object>,
    root: Dictionary,
    marks: Vec<Mark>,
    form: Form,
    layers: Layers,
    attached: Vec<(Vec<u8>, Object)>,
}

/// What can be shown and hidden.
#[derive(Default)]
struct Layers {
    all: Vec<Object>,
    hidden: Vec<Object>,
    /// What is said of them besides, all of it lists.
    more: Dictionary,
}

/// The notes on a page: links, fields and remarks.
struct Notes<'a> {
    targets: &'a Targets,
    fields: &'a Fields,
}

impl Book {
    pub fn new() -> Book {
        let mut file = Document::with_version("1.5");
        let list = file.new_object_id();
        Book {
            file,
            list,
            pages: Vec::new(),
            root: Dictionary::new(),
            marks: Vec::new(),
            form: Form::default(),
            layers: Layers::default(),
            attached: Vec::new(),
        }
    }

    /// Adds those of `pages`, the pages of `from`, that `order` lists. `whole` says that it is all of
    /// them, so what is attached to the file comes along.
    pub fn take(
        &mut self,
        from: Document,
        pages: &[Page],
        order: &[usize],
        whole: bool,
        cancel: &CancelToken,
    ) -> Result<(), NotMade> {
        if self.pages.len() + order.len() > MOST {
            return Err(NotMade::TooLarge);
        }
        if from.version > self.file.version {
            self.file.version.clone_from(&from.version);
        }
        let first: HashSet<usize> = order.iter().copied().collect();
        let taken = first.iter().filter_map(|index| pages[*index].id).collect();
        let targets = Targets::of(&from, pages, taken);
        let mut marks = outline::read(&from, &targets);
        let fields = Fields::of(&from);
        let boxes = first.iter().flat_map(|index| {
            let notes = list(&from, &pages[*index].dict, b"Annots");
            notes.iter().filter_map(|note| note.as_reference().ok())
        });
        let kept = fields.around(boxes);

        let mut mover = Mover::new(from, &mut self.file);
        let mut places = Vec::with_capacity(order.len());
        for page in pages {
            if let Some(id) = page.id {
                mover.set(id, None);
            }
        }
        let mut seen = HashSet::new();
        for index in order {
            let place = mover.free();
            let again = !seen.insert(*index);
            if let (false, Some(id)) = (again, pages[*index].id) {
                mover.set(id, Some(place));
            }
            places.push((*index, place, again));
            self.pages.push(place.into());
        }
        self.form.take(&mut mover, &fields, &kept);
        let notes = Notes {
            targets: &targets,
            fields: &fields,
        };
        for (index, place, again) in places {
            if cancel.is_cancelled() {
                return Err(NotMade::Cancelled);
            }
            let page = &pages[index];
            let mut dict = page.dict.clone();
            for key in LEFT {
                dict.remove(key);
            }
            dict.set("Type", "Page");
            dict.set("Parent", Object::Null);
            let form = &mut self.form;
            let on_it = if again {
                notes.again(&mut mover, form, page, place)
            } else {
                notes.once(&mut mover, page)
            };
            if on_it.is_empty() {
                dict.remove(b"Annots");
            } else {
                dict.set("Annots", on_it);
            }
            mover.put(place, dict);
            mover.set_again(HashMap::new());
            if let Ok(page) = mover.into.get_dictionary_mut(place) {
                page.set("Parent", self.list);
            }
        }
        outline::settle(&mut marks, &mut mover);
        self.marks.append(&mut marks);
        self.layers.take(&mut mover);
        take_about(&mut self.root, &mut self.attached, &mut mover, whole);
        mover.run(cancel)
    }

    pub fn done(self) -> Document {
        let mut file = self.file;
        let count = i64::try_from(self.pages.len()).unwrap_or(i64::MAX);
        let list = dictionary! { "Type" => "Pages", "Kids" => self.pages, "Count" => count };
        file.objects.insert(self.list, list.into());
        let mut root = self.root;
        root.set("Type", "Catalog");
        root.set("Pages", self.list);
        if !self.marks.is_empty() {
            root.set("Outlines", outline::write(&mut file, self.marks));
        }
        if let Some(form) = self.form.done() {
            root.set("AcroForm", form);
        }
        if let Some(layers) = self.layers.done() {
            root.set("OCProperties", layers);
        }
        if !self.attached.is_empty() {
            let mut known = Names::new();
            let named = self.attached.into_iter();
            let mut named: Vec<(Vec<u8>, Object)> = named
                .map(|(name, file)| (unique(&mut known, &name), file))
                .collect();
            // Who looks for a name goes by their order.
            named.sort_by(|one, other| one.0.cmp(&other.0));
            let named = named.into_iter();
            let named = named.flat_map(|(name, file)| [Object::string_literal(name), file]);
            let named: Vec<Object> = named.collect();
            let files = dictionary! { "EmbeddedFiles" => dictionary! { "Names" => named } };
            root.set("Names", files);
        }
        let root = file.add_object(root);
        file.trailer.set("Root", root);
        file
    }
}

impl Notes<'_> {
    /// Those of `page`, as they are in the old file. Links to pages that are not taken are left out.
    fn once(&self, mover: &mut Mover<'_>, page: &Page) -> Vec<Object> {
        let mut notes = Vec::new();
        for note in list(&mover.from, &page.dict, b"Annots").to_vec() {
            match note {
                Object::Reference(id) => {
                    let Some(Object::Dictionary(mut note)) = mover.from.objects.remove(&id) else {
                        continue;
                    };
                    let stays = self.mend(&mut mover.from, page, Some(id), &mut note);
                    mover.from.objects.insert(id, note.into());
                    if stays {
                        notes.push(id.into());
                    } else {
                        mover.set(id, None);
                    }
                }
                Object::Dictionary(mut note) => {
                    if self.mend(&mut mover.from, page, None, &mut note) {
                        notes.push(note.into());
                    }
                }
                _ => {}
            }
        }
        notes
    }

    /// Makes `note` one of the new file. `false` when there is nothing left of it.
    fn mend(
        &self,
        from: &mut Document,
        page: &Page,
        id: Option<ObjectId>,
        note: &mut Dictionary,
    ) -> bool {
        note.remove(b"StructParent");
        match page.id {
            Some(page) => note.set("P", page),
            None => _ = note.remove(b"P"),
        }
        let kind = |name: &str| note.get(b"Subtype").is_ok_and(|kind| kind == &name.into());
        let (is_link, is_box) = (kind("Link"), kind("Widget"));
        // The form does not know it, so what is above it would come along with all its boxes.
        if is_box && !id.is_some_and(|id| self.fields.has(id)) {
            self.fields.alone(from, id, note);
        }
        self.targets.mend(from, note) || !is_link
    }

    /// The same for one that is taken once more, at `place`: they are other notes then, which lead
    /// where the first ones do, and fields of their own.
    fn again(
        &self,
        mover: &mut Mover<'_>,
        form: &mut Form,
        page: &Page,
        place: ObjectId,
    ) -> Vec<Object> {
        let on_it = self.once(mover, page);
        let mut new: HashMap<_, _> = page.id.map(|id| (id, place)).into_iter().collect();
        let mut notes = Vec::new();
        for id in on_it.iter().filter_map(|note| note.as_reference().ok()) {
            if let Ok(note) = mover.from.get_dictionary(id).cloned() {
                let own = mover.free();
                new.insert(id, own);
                notes.push((id, own, note));
            }
        }
        mover.set_again(new);
        for (id, own, mut note) in notes {
            if self.fields.has(id) {
                let name = self.fields.alone(&mut mover.from, Some(id), &mut note);
                form.add(own, &mut note, &name);
            }
            mover.put(own, note);
        }
        on_it
    }
}

impl Layers {
    fn take(&mut self, mover: &mut Mover<'_>) {
        let from = &mover.from;
        let root = from.catalog().ok();
        let Some(about) = root.and_then(|root| part(from, root, b"OCProperties")) else {
            return;
        };
        let mut all = list(from, about, b"OCGs").to_vec();
        let none = Dictionary::new();
        let first = part(from, about, b"D").unwrap_or(&none);
        let mut hidden = list(from, first, b"OFF").to_vec();
        // Where they are hidden unless it says otherwise, it is said of each here.
        if entry(from, first, b"BaseState") == &"OFF".into() {
            let shown: HashSet<ObjectId> = list(from, first, b"ON")
                .iter()
                .filter_map(|layer| layer.as_reference().ok())
                .collect();
            let is_hidden =
                |layer: &&Object| layer.as_reference().is_ok_and(|id| !shown.contains(&id));
            hidden = all.iter().filter(is_hidden).cloned().collect();
        }
        let more = ["Order", "RBGroups", "Locked", "AS"];
        let mut more = more.map(|key| (key, list(from, first, key.as_bytes()).to_vec()));
        let more = more.iter_mut().map(|(key, more)| (*key, more));
        for (key, new) in more {
            let known = self
                .more
                .get_mut(key.as_bytes())
                .and_then(Object::as_array_mut);
            settle_into(mover, new);
            match known {
                Ok(known) => known.append(new),
                Err(_) if new.is_empty() => {}
                Err(_) => self.more.set(key, std::mem::take(new)),
            }
        }
        settle_into(mover, &mut all);
        settle_into(mover, &mut hidden);
        self.all.append(&mut all);
        self.hidden.append(&mut hidden);
    }

    fn done(self) -> Option<Dictionary> {
        let mut first = self.more;
        first.set("OFF", self.hidden);
        let all = self.all;
        (!all.is_empty()).then(|| dictionary! { "OCGs" => all, "D" => first })
    }
}

fn settle_into(mover: &mut Mover<'_>, list: &mut [Object]) {
    for object in list {
        mover.settle(object);
    }
}

/// Takes what the root of the old file says of all its pages, and what is attached to it if it comes
/// `whole`.
fn take_about(
    root: &mut Dictionary,
    attached: &mut Vec<(Vec<u8>, Object)>,
    mover: &mut Mover<'_>,
    whole: bool,
) {
    let Ok(old) = mover.from.catalog().cloned() else {
        return;
    };
    let one: &[&[u8]] = if whole { &[] } else { &OF_ONE };
    for key in OF_PAGES.iter().chain(one) {
        if let (false, Ok(value)) = (root.has(key), old.get(key)) {
            let mut value = value.clone();
            mover.settle(&mut value);
            root.set(*key, value);
        }
    }
    if !whole && let Ok(about) = mover.from.trailer.get(b"Info") {
        let mut about = about.clone();
        mover.settle(&mut about);
        mover.into.trailer.set("Info", about);
    }
    if whole {
        let names = part(&mover.from, &old, b"Names");
        let files = names.map(|names| entry(&mover.from, names, b"EmbeddedFiles"));
        let files = files.map_or_else(Vec::new, |files| named(&mover.from, files));
        for (name, mut file) in files {
            mover.settle(&mut file);
            attached.push((name, file));
        }
    }
}
