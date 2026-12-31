//! The fields of forms.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, decode_text_string, dictionary, text_string};

use super::copy::Mover;
use super::open::{entry, found, list, part, shared};
use super::target::{Names, unique};

/// How deep fields may lie in each other, and the most of a file.
const DEEPEST: usize = 32;
const MOST: usize = 200_000;
/// The most letters of the name of each field that are in one made of several.
const NAME: usize = 100;
/// What a field has of those it is in, when it does not say it itself.
const HANDED_DOWN: [&[u8]; 10] = [
    b"FT", b"Ff", b"V", b"DV", b"DA", b"Q", b"MaxLen", b"Opt", b"TI", b"TU",
];

/// The fields of a file, in their order, each with the one it is in.
pub(super) struct Fields {
    order: Vec<ObjectId>,
    above: HashMap<ObjectId, Option<ObjectId>>,
}

impl Fields {
    pub fn of(from: &Document) -> Fields {
        let mut fields = Fields {
            order: Vec::new(),
            above: HashMap::new(),
        };
        let root = from.catalog().ok();
        let form = root.and_then(|root| part(from, root, b"AcroForm"));
        let mut waiting: Vec<(ObjectId, Option<ObjectId>, usize)> = Vec::new();
        let mut wait = |kids: &[Object], above: Option<ObjectId>, deep: usize| {
            let kids = kids.iter().rev().filter_map(|kid| kid.as_reference().ok());
            waiting.extend(kids.map(|kid| (kid, above, deep)));
            waiting.pop()
        };
        let mut next = form.and_then(|form| wait(list(from, form, b"Fields"), None, 0));
        while let Some((id, above, deep)) = next {
            let mut kids: &[Object] = &[];
            let new = deep < DEEPEST && fields.order.len() < MOST;
            if new
                && !fields.above.contains_key(&id)
                && let Ok(field) = from.get_dictionary(id)
            {
                fields.order.push(id);
                fields.above.insert(id, above);
                kids = list(from, field, b"Kids");
            }
            next = wait(kids, Some(id), deep + 1);
        }
        fields
    }

    pub fn has(&self, id: ObjectId) -> bool {
        self.above.contains_key(&id)
    }

    /// `boxes`, which are on pages, and the fields they are in.
    pub fn around(&self, boxes: impl Iterator<Item = ObjectId>) -> HashSet<ObjectId> {
        let mut around = HashSet::new();
        for id in boxes.filter(|id| self.has(*id)) {
            let mut next = Some(id);
            while let Some(id) = next.filter(|id| around.insert(*id)) {
                next = self.above.get(&id).copied().flatten();
            }
        }
        around
    }

    /// Makes `field`, a box on a page whose number is `id`, one that needs none above it, and gives
    /// the name it has with theirs.
    pub fn alone(
        &self,
        from: &mut Document,
        id: Option<ObjectId>,
        field: &mut Dictionary,
    ) -> String {
        let name = |from: &Document, field: &Dictionary| {
            let name = decode_text_string(entry(from, field, b"T")).ok()?;
            let name: String = name.chars().take(NAME).collect();
            (!name.is_empty()).then_some(name)
        };
        let mut names: Vec<String> = name(from, field).into_iter().collect();
        let known = id.and_then(|id| self.above.get(&id).copied());
        let parent = |field: &Dictionary| field.get(b"Parent").and_then(Object::as_reference).ok();
        let mut next = known.unwrap_or_else(|| parent(field));
        for _ in 0..DEEPEST {
            let Some(id) = next else {
                break;
            };
            for key in HANDED_DOWN {
                if !field.has(key)
                    && let Some(value) = shared(from, id, key)
                {
                    field.set(key, value);
                }
            }
            let Ok(above) = from.get_dictionary(id) else {
                break;
            };
            names.extend(name(from, above));
            next = parent(above);
        }
        field.remove(b"Parent");
        field.remove(b"Kids");
        names.reverse();
        names.join("_").replace('.', "_")
    }
}

/// The form of a file in the making.
#[derive(Default)]
pub(super) struct Form {
    fields: Vec<Object>,
    /// The names of those: two of the same name would be one field.
    names: Names,
    /// Those that are reckoned anew when another changes, in their order.
    reckoned: Vec<Object>,
    /// The fonts and the like that the fields are written with.
    fonts: Dictionary,
    /// What it says for all fields.
    about: Dictionary,
}

impl Form {
    /// Takes those of `fields` that `kept` names. The others stay behind.
    pub fn take(&mut self, mover: &mut Mover<'_>, fields: &Fields, kept: &HashSet<ObjectId>) {
        for id in &fields.order {
            if !kept.contains(id) {
                mover.set(*id, None);
            }
        }
        let root = mover.from.catalog().ok();
        let form = root.and_then(|root| part(&mover.from, root, b"AcroForm"));
        let Some(form) = form.cloned().filter(|_| !kept.is_empty()) else {
            return;
        };
        for id in fields.order.iter().filter(|id| kept.contains(id)) {
            let Some(Object::Dictionary(mut field)) = mover.from.objects.remove(id) else {
                continue;
            };
            let above = fields.above.get(id).copied().flatten();
            self.mend(&mover.from, &form, &mut field, above, kept);
            mover.from.objects.insert(*id, field.into());
            if above.is_none() {
                self.fields.extend(mover.place(*id).map(Object::Reference));
            }
        }
        for field in list(&mover.from, &form, b"CO").to_vec() {
            let field = field.as_reference().ok().filter(|id| kept.contains(id));
            let field = field.and_then(|id| mover.place(id));
            self.reckoned.extend(field.map(Object::Reference));
        }
        self.take_fonts(mover, &form);
        for key in ["DA", "Q", "NeedAppearances"] {
            if let (false, Ok(value)) = (self.about.has(key.as_bytes()), form.get(key.as_bytes())) {
                let mut value = value.clone();
                mover.settle(&mut value);
                self.about.set(key, value);
            }
        }
    }

    /// Makes `field`, which is in the field `above`, one of the new form.
    fn mend(
        &mut self,
        from: &Document,
        form: &Dictionary,
        field: &mut Dictionary,
        above: Option<ObjectId>,
        kept: &HashSet<ObjectId>,
    ) {
        let is_kept = |kid: &&Object| kid.as_reference().is_ok_and(|id| kept.contains(&id));
        let kids = list(from, field, b"Kids").iter().filter(is_kept).cloned();
        let kids: Vec<Object> = kids.collect();
        if kids.is_empty() {
            field.remove(b"Kids");
        } else {
            field.set("Kids", kids);
        }
        // A signature is about the bytes of the file it was in, so it does not hold here.
        if part(from, field, b"V").is_some_and(is_signature) {
            for key in OF_SIGNED {
                field.remove(key);
            }
        }
        if let Some(above) = above {
            field.set("Parent", above);
            return;
        }
        field.remove(b"Parent");
        if let Object::String(name, how) = entry(from, field, b"T") {
            let name = Object::String(unique(&mut self.names, name), *how);
            field.set("T", name);
        }
        // The form it goes into may say something else for all fields.
        for key in ["DA", "Q"] {
            if let (false, Ok(value)) = (field.has(key.as_bytes()), form.get(key.as_bytes())) {
                field.set(key, value.clone());
            }
        }
    }

    fn take_fonts(&mut self, mover: &mut Mover<'_>, form: &Dictionary) {
        let kinds = part(&mover.from, form, b"DR").cloned().unwrap_or_default();
        for (kind, all) in kinds {
            let Ok(all) = found(&mover.from, &all).as_dict().cloned() else {
                continue;
            };
            let known = self.fonts.get(&kind).and_then(Object::as_dict).cloned();
            let mut known = known.unwrap_or_default();
            for (name, mut value) in all {
                if !known.has(&name) {
                    mover.settle(&mut value);
                    known.set(name, value);
                }
            }
            self.fonts.set(kind, known);
        }
    }

    /// Adds the box `id`, `field`, whose name is `name` or nearly so.
    pub fn add(&mut self, id: ObjectId, field: &mut Dictionary, name: &str) {
        if let Object::String(name, how) = text_string(name) {
            field.set("T", Object::String(unique(&mut self.names, &name), how));
        }
        self.fields.push(Object::Reference(id));
    }

    /// What the root of the file says of it; `None` when there are no fields.
    pub fn done(self) -> Option<Dictionary> {
        if self.fields.is_empty() {
            return None;
        }
        let mut form = self.about;
        form.extend(&dictionary! { "Fields" => self.fields });
        if !self.reckoned.is_empty() {
            form.set("CO", self.reckoned);
        }
        if !self.fonts.is_empty() {
            form.set("DR", self.fonts);
        }
        Some(form)
    }
}

/// What a field has that is signed: the signature, and what may be done to the file from then on.
const OF_SIGNED: [&[u8]; 3] = [b"V", b"Lock", b"SV"];

fn is_signature(value: &Dictionary) -> bool {
    value.has(b"ByteRange") || value.has_type(b"Sig") || value.has_type(b"DocTimeStamp")
}

/// Takes the signatures out of `document`, and what it says of them: they are about the bytes of the file
/// as it was, so readers would warn of one that is written anew. Says whether there were any.
pub(super) fn unsign(document: &mut Document) -> bool {
    let all = document.objects.iter();
    let signatures = all.filter(|(_, object)| object.as_dict().is_ok_and(is_signature));
    let signatures: HashSet<ObjectId> = signatures.map(|(id, _)| *id).collect();
    let mut any = false;
    for object in document.objects.values_mut() {
        if let Object::Dictionary(dict) = object {
            let is_signed = dict.get(b"V").is_ok_and(|value| match value {
                Object::Reference(id) => signatures.contains(id),
                value => value.as_dict().is_ok_and(is_signature),
            });
            if is_signed {
                any = true;
                for key in OF_SIGNED {
                    dict.remove(key);
                }
            }
        }
    }
    let Ok(root) = document.catalog_mut() else {
        return any;
    };
    // The changes that the signatures allow, and what shows later that they held.
    any |= root.remove(b"Perms").is_some();
    root.remove(b"DSS");
    let form = match root.get_mut(b"AcroForm") {
        Ok(Object::Reference(id)) => {
            let id = *id;
            document.get_dictionary_mut(id).ok()
        }
        Ok(Object::Dictionary(form)) => Some(form),
        _ => None,
    };
    if let Some(form) = form {
        form.remove(b"SigFlags");
    }
    any
}
