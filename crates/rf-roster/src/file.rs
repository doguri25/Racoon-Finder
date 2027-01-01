//! The text the classes are kept as: JSON with a version,
//! `{"version":1,"next":9,"classes":[…],"ours":[…]}`.
//!
//! Who reads the file must know why it could not be read: one of a newer app is to be left as it is, and a
//! broken one is to be moved aside. Neither may be taken for an empty one, which the next save would put
//! in its place. The reasons say nothing of what is in the file, as it is full of names.

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::class::{Class, ClassId, Pupil, PupilId, Rest, Roster, Who};

/// The version of the file this build writes. One with a higher version is not read, as what it says may
/// have another meaning; a key that is only new needs no new version, and is written back.
const VERSION: u64 = 1;

/// The highest id that is taken from a file. The app would have to give one a second for a lifetime.
const MOST_ID: u32 = u32::MAX / 2;

/// Why a text gives no classes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoRoster {
    /// A newer version of the app wrote it. It is to be left as it is.
    Newer,
    /// Cut, or changed into something this app does not write.
    Broken,
}

/// The one thing that is read of a file of any version.
#[derive(Deserialize)]
struct Version {
    version: u64,
}

#[derive(Deserialize)]
struct StoredFile {
    #[serde(default)]
    next: u32,
    classes: Vec<StoredClass>,
    #[serde(default)]
    ours: Vec<String>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Deserialize)]
struct StoredClass {
    id: u32,
    name: String,
    #[serde(default)]
    grade: Option<u8>,
    #[serde(default)]
    room: Option<u8>,
    pupils: Vec<StoredPupil>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Deserialize)]
struct StoredPupil {
    id: u32,
    #[serde(default)]
    number: Option<u16>,
    name: String,
    #[serde(default)]
    also: Vec<String>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    left: bool,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

/// The classes that `text` says.
pub fn from_text(text: &str) -> Result<Roster, NoRoster> {
    // Some editors put a mark of three bytes at the start of what they save.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let broken = |_| NoRoster::Broken;
    let Version { version } = serde_json::from_str(text).map_err(broken)?;
    match version {
        VERSION => {}
        0 => return Err(NoRoster::Broken),
        _ => return Err(NoRoster::Newer),
    }
    let stored: StoredFile = serde_json::from_str(text).map_err(broken)?;
    let mut roster = Roster {
        ours: stored.ours,
        next: stored.next,
        ..Roster::default()
    };
    roster.rest.file = stored.rest;
    roster.rest.file.remove("version");
    for class in stored.classes {
        let class = read_class(class, &mut roster.rest);
        roster.classes.push(class);
    }
    if has_usable_ids(&roster) {
        Ok(roster)
    } else {
        Err(NoRoster::Broken)
    }
}

fn read_class(stored: StoredClass, rest: &mut Rest) -> Class {
    let id = ClassId(stored.id);
    if !stored.rest.is_empty() {
        rest.classes.insert(id, stored.rest);
    }
    let pupils = stored.pupils.into_iter().map(|stored| {
        let pupil = PupilId(stored.id);
        if !stored.rest.is_empty() {
            rest.pupils.insert(Who { class: id, pupil }, stored.rest);
        }
        Pupil {
            id: pupil,
            number: stored.number,
            name: stored.name,
            also: stored.also,
            note: stored.note,
            left: stored.left,
        }
    });
    let mut class = Class {
        id,
        name: stored.name,
        grade: stored.grade,
        room: stored.room,
        pupils: pupils.collect(),
    };
    class.put_in_order();
    class
}

/// Whether each id of `roster` means one class or one pupil, and there are ids left to give.
fn has_usable_ids(roster: &Roster) -> bool {
    let mut classes = HashSet::new();
    roster.next <= MOST_ID
        && roster.classes.iter().all(|class| {
            let mut pupils = HashSet::new();
            class.id.0 <= MOST_ID
                && classes.insert(class.id)
                && class
                    .pupils
                    .iter()
                    .all(|pupil| pupil.id.0 <= MOST_ID && pupils.insert(pupil.id))
        })
}

/// The text that keeps `roster`.
pub fn to_text(roster: &Roster) -> String {
    let classes = roster
        .classes
        .iter()
        .map(|class| class_value(roster, class));
    let classes: Vec<Value> = classes.collect();
    let mut file = roster.rest.file.clone();
    put(&mut file, "version", VERSION);
    put(&mut file, "next", roster.next);
    put(&mut file, "classes", classes);
    put(&mut file, "ours", roster.ours.clone());
    // A value is written without a way to fail; what could fail might leave an empty file.
    format!("{}\n", Value::Object(file))
}

fn class_value(roster: &Roster, class: &Class) -> Value {
    let pupils = class.pupils.iter().map(|pupil| {
        let who = Who {
            class: class.id,
            pupil: pupil.id,
        };
        pupil_value(pupil, roster.rest.pupils.get(&who))
    });
    let pupils: Vec<Value> = pupils.collect();
    let mut value = roster
        .rest
        .classes
        .get(&class.id)
        .cloned()
        .unwrap_or_default();
    put(&mut value, "id", class.id.0);
    put(&mut value, "name", class.name.clone());
    put(&mut value, "grade", class.grade);
    put(&mut value, "room", class.room);
    put(&mut value, "pupils", pupils);
    Value::Object(value)
}

fn pupil_value(pupil: &Pupil, rest: Option<&Map<String, Value>>) -> Value {
    let mut value = rest.cloned().unwrap_or_default();
    put(&mut value, "id", pupil.id.0);
    put(&mut value, "number", pupil.number);
    put(&mut value, "name", pupil.name.clone());
    put(&mut value, "also", pupil.also.clone());
    put(&mut value, "note", pupil.note.clone());
    put(&mut value, "left", pupil.left);
    Value::Object(value)
}

fn put(map: &mut Map<String, Value>, name: &str, value: impl Into<Value>) {
    map.insert(name.to_owned(), value.into());
}
