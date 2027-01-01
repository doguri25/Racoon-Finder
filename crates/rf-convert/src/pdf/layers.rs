//! What of a file is on layers that are not shown. Who reads its pages skips that, so they are read once more
//! from a copy of the file that shows it.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::open::{entry, list, part};

/// What those dictionaries are that say of several layers when something is shown.
const SEVERAL: &[u8] = b"OCMD";

/// A file with layers that are not shown.
pub(super) struct Layers {
    document: Document,
    all: Vec<Object>,
    off: Vec<Object>,
}

impl Layers {
    /// Those of `document`; `None` when all of it is shown.
    pub fn of(document: Document) -> Option<Layers> {
        let root = document.catalog().ok()?;
        let layers = part(&document, root, b"OCProperties")?;
        let looks = part(&document, layers, b"D")?;
        let all = list(&document, layers, b"OCGs").to_vec();
        let mut off = list(&document, looks, b"OFF").to_vec();
        if entry(&document, looks, b"BaseState") == &"OFF".into() {
            let on = list(&document, looks, b"ON").iter();
            let on: HashSet<ObjectId> = on.filter_map(|layer| layer.as_reference().ok()).collect();
            let is_off = |layer: &&Object| layer.as_reference().is_ok_and(|id| !on.contains(&id));
            off.extend(all.iter().filter(is_off).cloned());
        }
        // Some of what is on a page may be shown where others are off only.
        let is_contrary = |object: &Object| {
            let looks = object.as_dict().ok().filter(|dict| dict.has_type(SEVERAL));
            let when = looks.map(|dict| entry(&document, dict, b"P"));
            when.is_some_and(|when| [&"AllOff".into(), &"AnyOff".into()].contains(&when))
        };
        let hides_some = !off.is_empty() || document.objects.values().any(is_contrary);
        hides_some.then_some(Layers { document, all, off })
    }

    /// A file that shows all of them, or, `alone`, those alone that this one does not: what is on two of them
    /// may be at the same place, where nobody could read both. What is on no layer is shown in any case.
    pub fn shown(&mut self, alone: bool) -> Option<Vec<u8>> {
        for object in self.document.objects.values_mut() {
            if let Ok(dict) = object.as_dict_mut()
                && dict.has_type(SEVERAL)
            {
                // Now it is shown where any of them is.
                dict.remove(b"P");
            }
        }
        let root = self.document.catalog_mut().ok()?;
        if alone {
            let mut looks = Dictionary::new();
            looks.set("BaseState", "OFF");
            looks.set("ON", self.off.clone());
            let mut layers = Dictionary::new();
            layers.set("OCGs", self.all.clone());
            layers.set("D", looks);
            root.set("OCProperties", layers);
        } else {
            root.remove(b"OCProperties");
        }
        let mut bytes = Vec::new();
        self.document.save_to(&mut bytes).ok()?;
        Some(bytes)
    }
}
