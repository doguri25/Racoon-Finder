//! The classes of a teacher and their pupils.

use std::collections::{HashMap, HashSet};
use std::fmt;

use serde_json::{Map, Value};

use crate::key::{key, shown, unmarked};
use crate::paste::{Draft, NewPupil};

/// The most classes that are kept.
pub const MOST_CLASSES: usize = 50;
/// The most pupils of a class.
pub const MOST_PUPILS: usize = 200;

/// A class. It is not given again, not even after the class is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClassId(pub u32);

/// A pupil of a class. It is not given again, not even after the pupil is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PupilId(pub u32);

/// A pupil among those of all classes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Who {
    pub class: ClassId,
    pub pupil: PupilId,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Pupil {
    pub id: PupilId,
    /// The number in the class, just as the list has it: numbers of pupils who left stay free.
    pub number: Option<u16>,
    /// As [`shown`] writes it.
    pub name: String,
    /// Other names that mean this pupil: a name from abroad in other letters, say.
    pub also: Vec<String>,
    pub note: String,
    /// Whether the pupil has left the class.
    pub left: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Class {
    pub id: ClassId,
    pub name: String,
    pub grade: Option<u8>,
    pub room: Option<u8>,
    /// In the order of their numbers, those without one last.
    pub pupils: Vec<Pupil>,
}

impl Class {
    /// Puts the pupils in the order of their numbers, after one was changed.
    pub fn put_in_order(&mut self) {
        self.pupils
            .sort_by_key(|pupil| (pupil.number.is_none(), pupil.number));
    }
}

/// More than is kept: nothing was taken over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TooMany {
    Classes,
    Pupils,
}

/// All classes, and what of the school's own is no personal data.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Roster {
    pub classes: Vec<Class>,
    /// Phones, mails and addresses of the school, as they were written.
    pub ours: Vec<String>,
    /// The id that is given next. One for classes and pupils together.
    pub(crate) next: u32,
    pub(crate) rest: Rest,
}

/// What the file says that this version of the app does not know. It is written back.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Rest {
    pub(crate) file: Map<String, Value>,
    pub(crate) classes: HashMap<ClassId, Map<String, Value>>,
    pub(crate) pupils: HashMap<Who, Map<String, Value>>,
}

impl Roster {
    /// Puts a class in as a new one.
    pub fn add(&mut self, class: Draft) -> Result<ClassId, TooMany> {
        let id = ClassId(self.next_id());
        self.put(id, class)?;
        Ok(id)
    }

    /// Puts `class` in the place of the class `id`. Pupils of the same name keep their id and other names.
    /// What the draft does not say of the class (its name, grade and room) stays. A class that is gone
    /// meanwhile, deleted in another window, is put in again.
    pub fn replace(&mut self, id: ClassId, class: Draft) -> Result<(), TooMany> {
        let Some(at) = self.classes.iter().position(|old| old.id == id) else {
            return self.put(id, class);
        };
        if class.pupils.len() > MOST_PUPILS {
            return Err(TooMany::Pupils);
        }
        let mut kept = keepers(&self.classes[at].pupils, &class.pupils);
        let pupils = class.pupils.into_iter().enumerate();
        let pupils = pupils.map(|(place, new)| match kept.remove(&place) {
            Some(old) => Pupil {
                id: old.id,
                also: old.also,
                ..pupil(old.id, new)
            },
            None => pupil(PupilId(self.next_id()), new),
        });
        let pupils: Vec<Pupil> = pupils.collect();
        let ids: HashSet<PupilId> = pupils.iter().map(|pupil| pupil.id).collect();
        let gone = |who: &Who| who.class == id && !ids.contains(&who.pupil);
        self.rest.pupils.retain(|who, _| !gone(who));
        let old = &mut self.classes[at];
        if !class.name.is_empty() {
            old.name = class.name;
        }
        old.grade = class.grade.or(old.grade);
        old.room = class.room.or(old.room);
        old.pupils = pupils;
        old.put_in_order();
        Ok(())
    }

    /// Puts one more pupil in a class; `None` when that is gone.
    pub fn add_pupil(&mut self, class: ClassId, new: NewPupil) -> Result<Option<Who>, TooMany> {
        let id = PupilId(self.next_id());
        let Some(class) = self.classes.iter_mut().find(|old| old.id == class) else {
            return Ok(None);
        };
        if class.pupils.len() >= MOST_PUPILS {
            return Err(TooMany::Pupils);
        }
        class.pupils.push(pupil(id, new));
        class.put_in_order();
        Ok(Some(Who {
            class: class.id,
            pupil: id,
        }))
    }

    /// Takes a class away; `false` when it is gone already.
    pub fn remove(&mut self, id: ClassId) -> bool {
        let before = self.classes.len();
        // So that its ids count as given, whoever put it in.
        self.next = self.next_id();
        self.classes.retain(|class| class.id != id);
        self.rest.classes.remove(&id);
        self.rest.pupils.retain(|who, _| who.class != id);
        self.classes.len() < before
    }

    pub fn get(&self, who: Who) -> Option<&Pupil> {
        let class = self.classes.iter().find(|class| class.id == who.class)?;
        class.pupils.iter().find(|pupil| pupil.id == who.pupil)
    }

    fn put(&mut self, id: ClassId, class: Draft) -> Result<(), TooMany> {
        if self.classes.len() >= MOST_CLASSES {
            return Err(TooMany::Classes);
        }
        if class.pupils.len() > MOST_PUPILS {
            return Err(TooMany::Pupils);
        }
        let pupils = class.pupils.into_iter();
        let pupils = pupils.map(|new| pupil(PupilId(self.next_id()), new));
        let mut class = Class {
            id,
            name: class.name,
            grade: class.grade,
            room: class.room,
            pupils: pupils.collect(),
        };
        class.put_in_order();
        self.classes.push(class);
        Ok(())
    }

    /// An id that nobody has or had.
    fn next_id(&mut self) -> u32 {
        let pupils = |class: &Class| class.pupils.iter().map(|pupil| pupil.id.0).max();
        let used = self
            .classes
            .iter()
            .map(|class| pupils(class).max(Some(class.id.0)));
        let free = used.max().flatten().unwrap_or(0).saturating_add(1);
        let id = self.next.max(free);
        self.next = id.saturating_add(1);
        id
    }
}

/// The pupil that `new` becomes.
fn pupil(id: PupilId, new: NewPupil) -> Pupil {
    let name = shown(&new.name);
    // `김하늘A` is only how the list tells two pupils apart. Everybody writes `김하늘`, and it must be known.
    let also = unmarked(&name).map(str::to_owned).into_iter().collect();
    Pupil {
        id,
        number: new.number,
        name,
        also,
        note: new.note,
        left: new.left,
    }
}

/// Which of the `old` pupils each of the `new` ones is, by its place there: one of the same name, and of
/// several the one with the same number first.
fn keepers(old: &[Pupil], new: &[NewPupil]) -> HashMap<usize, Pupil> {
    let mut of_name: HashMap<String, Vec<&Pupil>> = HashMap::new();
    for pupil in old.iter().rev() {
        of_name.entry(key(&pupil.name)).or_default().push(pupil);
    }
    let keys: Vec<String> = new.iter().map(|pupil| key(&pupil.name)).collect();
    let mut kept = HashMap::new();
    for by_number in [true, false] {
        for (place, pupil) in new.iter().enumerate() {
            if kept.contains_key(&place) {
                continue;
            }
            let Some(same) = of_name.get_mut(&keys[place]) else {
                continue;
            };
            // From behind, where the first of them is.
            let at = same
                .iter()
                .rposition(|old| !by_number || old.number == pupil.number);
            if let Some(at) = at {
                kept.insert(place, same.remove(at).clone());
            }
        }
    }
    kept
}

/// Tells numbers of things, never a name or a number of a pupil.
impl fmt::Debug for Pupil {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pupil")
            .field("id", &self.id)
            .field("also", &self.also.len())
            .field("left", &self.left)
            .finish_non_exhaustive()
    }
}

/// Tells numbers of things, never a name.
impl fmt::Debug for Class {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Class")
            .field("id", &self.id)
            .field("pupils", &self.pupils.len())
            .finish_non_exhaustive()
    }
}

/// Tells numbers of things, never a name.
impl fmt::Debug for Roster {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Roster")
            .field("classes", &self.classes)
            .field("ours", &self.ours.len())
            .finish_non_exhaustive()
    }
}
