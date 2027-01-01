//! The manifest and the lists of a backup as JSON.
//!
//! The lists are flat: an item says by its number which folder or collection it is in. So one look at
//! a list as it is read tells how much there is in all, and it is left where it is too much: what a
//! file of a few megabytes unpacks to would take hundreds of them as items. A tag is written once, and
//! an item has its number, so that as many as the app lets one give are still few bytes.
//!
//! A key that is not known is left out: a later version may have added it.

use std::borrow::Cow;
use std::fmt;
use std::marker::PhantomData;

use serde::de::{Error, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::FORMAT;
use crate::part::{
    At, Backup, Collection, Item, Labelled, MOST_KINDS, MOST_LABELLED, MOST_LISTED, MOST_TAGS,
    Manifest, Part, System, Worn, is_disk_id,
};
use crate::place::Place;

/// The most collections, and the most names of labels.
const MOST_NAMES: usize = 1_000;
/// The most names on the way from a disk to a folder, and in all.
const MOST_WAY: usize = 1_024;
const MOST_WAYS_IN_ALL: usize = 500_000;
/// The most characters of the app's version.
const LONGEST_VERSION: usize = 20;
/// The last second of the year 9999: no later day can be shown.
const LAST_SECOND: i64 = 253_402_300_799;

/// What is said of a list that is longer than it may be, which stops its reading.
const TOO_MANY: &str = "a list is longer than that of a backup";

/// Whether the reading stopped at a list that is too long.
pub(crate) fn is_too_many(error: &serde_json::Error) -> bool {
    error.to_string().starts_with(TOO_MANY)
}

/// A list that stops as it is read, once it has more items than `most`, or its items more than
/// `most_within` in all, which `within` counts.
struct List<T> {
    most: usize,
    most_within: usize,
    within: fn(&T) -> usize,
    of: PhantomData<T>,
}

impl<'de, T: Deserialize<'de>> Visitor<'de> for List<T> {
    type Value = Vec<T>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Vec<T>, A::Error> {
        let mut list = Vec::new();
        let mut within = 0;
        while let Some(item) = items.next_element()? {
            within += (self.within)(&item);
            if list.len() == self.most || within > self.most_within {
                return Err(A::Error::custom(TOO_MANY));
            }
            list.push(item);
        }
        // There can be a hundred thousand lists of a few tags, with as much room again in each.
        list.shrink_to_fit();
        Ok(list)
    }
}

/// A list of `most` items at most.
fn listed<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    from: D,
    most: usize,
) -> Result<Vec<T>, D::Error> {
    listed_within(from, most, 0, |_| 0)
}

/// A list of `most` items at most, which have `most_within` in all at most.
fn listed_within<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    from: D,
    most: usize,
    most_within: usize,
    within: fn(&T) -> usize,
) -> Result<Vec<T>, D::Error> {
    from.deserialize_seq(List {
        most,
        most_within,
        within,
        of: PhantomData,
    })
}

/// What is read of a manifest first: the numbers that say whether the rest can be.
#[derive(Deserialize)]
pub(crate) struct Numbers {
    pub(crate) format: Option<u64>,
    pub(crate) settings: Option<u64>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct WrittenManifest<'a> {
    format: u32,
    settings: u32,
    app: Cow<'a, str>,
    system: System,
    made: i64,
    parts: Vec<Cow<'a, str>>,
}

impl<'a> WrittenManifest<'a> {
    pub(crate) fn of(manifest: &'a Manifest) -> WrittenManifest<'a> {
        let parts = manifest.parts.iter().map(|part| part.id().into());
        WrittenManifest {
            format: FORMAT,
            settings: manifest.settings,
            app: version(&manifest.app).into(),
            system: manifest.system,
            made: manifest.made,
            parts: parts.collect(),
        }
    }

    pub(crate) fn read(self) -> Manifest {
        let listed = |part: &Part| self.parts.iter().any(|id| id == part.id());
        Manifest {
            format: self.format,
            settings: self.settings,
            app: version(&self.app).to_owned(),
            system: self.system,
            made: self.made.clamp(0, LAST_SECOND),
            parts: Part::ALL.into_iter().filter(listed).collect(),
        }
    }
}

/// `text` when it looks like a version of the app, which is shown to the user, and else nothing.
fn version(text: &str) -> &str {
    let fits = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-');
    if text.len() <= LONGEST_VERSION && text.chars().all(fits) {
        text
    } else {
        ""
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct WrittenCollections<'a> {
    #[serde(deserialize_with = "names")]
    names: Vec<Cow<'a, str>>,
    #[serde(deserialize_with = "items")]
    items: Vec<WrittenItem<'a>>,
}

#[derive(Serialize, Deserialize)]
struct WrittenItem<'a> {
    #[serde(rename = "in")]
    within: usize,
    at: Cow<'a, Place>,
    #[serde(default, skip_serializing_if = "is_file")]
    dir: bool,
}

fn names<'de, D: Deserializer<'de>, T: Deserialize<'de>>(from: D) -> Result<Vec<T>, D::Error> {
    listed(from, MOST_NAMES)
}

fn items<'a, 'de, D: Deserializer<'de>>(from: D) -> Result<Vec<WrittenItem<'a>>, D::Error> {
    listed(from, MOST_LISTED)
}

/// What is not said of a file, which most items are.
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde gives a reference to what it may leave out"
)]
fn is_file(dir: &bool) -> bool {
    !dir
}

impl<'a> WrittenCollections<'a> {
    pub(crate) fn of(backup: &'a Backup) -> WrittenCollections<'a> {
        let all = backup.collections.iter();
        let items = all.clone().enumerate().flat_map(|(within, collection)| {
            collection.items.iter().map(move |item| WrittenItem {
                within,
                at: Cow::Borrowed(&item.at),
                dir: item.dir,
            })
        });
        WrittenCollections {
            names: all.map(|one| Cow::from(&one.name)).collect(),
            items: items.collect(),
        }
    }

    /// The collections, or `None` when an item is in none of them.
    pub(crate) fn read(self) -> Option<Vec<Collection>> {
        let empty = |name: Cow<'_, str>| Collection {
            name: name.into_owned(),
            items: Vec::new(),
        };
        let mut all: Vec<Collection> = self.names.into_iter().map(empty).collect();
        for item in self.items {
            all.get_mut(item.within)?.items.push(Item {
                at: item.at.into_owned(),
                dir: item.dir,
            });
        }
        Some(all)
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct WrittenLabels<'a> {
    /// The key of a label and the name the user gave it.
    #[serde(deserialize_with = "names")]
    names: Vec<(Cow<'a, str>, Cow<'a, str>)>,
    /// The different tags.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "kinds"
    )]
    tags: Vec<Cow<'a, str>>,
    #[serde(deserialize_with = "folders")]
    folders: Vec<WrittenFolder<'a>>,
    #[serde(deserialize_with = "all_worn")]
    items: Vec<WrittenWorn<'a>>,
}

/// A folder: where it is, or its disk, where that was, and the way from there.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct WrittenFolder<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<Cow<'a, Place>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disk: Option<Cow<'a, str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    root: Option<Cow<'a, Place>>,
    #[serde(skip_serializing_if = "<[String]>::is_empty", deserialize_with = "way")]
    way: Cow<'a, [String]>,
}

#[derive(Serialize, Deserialize)]
struct WrittenWorn<'a> {
    #[serde(rename = "in")]
    within: usize,
    name: Cow<'a, str>,
    #[serde(default, skip_serializing_if = "is_file")]
    dir: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<Cow<'a, str>>,
    #[serde(
        default,
        skip_serializing_if = "<[u16]>::is_empty",
        deserialize_with = "tags"
    )]
    tags: Cow<'a, [u16]>,
}

fn way<'a, 'de, D: Deserializer<'de>>(from: D) -> Result<Cow<'a, [String]>, D::Error> {
    listed(from, MOST_WAY).map(Cow::Owned)
}

fn tags<'a, 'de, D: Deserializer<'de>>(from: D) -> Result<Cow<'a, [u16]>, D::Error> {
    listed(from, MOST_TAGS).map(Cow::Owned)
}

fn kinds<'de, D: Deserializer<'de>, T: Deserialize<'de>>(from: D) -> Result<Vec<T>, D::Error> {
    listed(from, MOST_KINDS)
}

fn folders<'a, 'de, D: Deserializer<'de>>(from: D) -> Result<Vec<WrittenFolder<'a>>, D::Error> {
    listed_within(from, MOST_LABELLED, MOST_WAYS_IN_ALL, |folder| {
        WrittenFolder::way(folder).len()
    })
}

fn all_worn<'a, 'de, D: Deserializer<'de>>(from: D) -> Result<Vec<WrittenWorn<'a>>, D::Error> {
    listed(from, MOST_LABELLED)
}

impl<'a> WrittenFolder<'a> {
    fn of(at: &'a At) -> WrittenFolder<'a> {
        match at {
            At::Folder(place) => WrittenFolder {
                at: Some(Cow::Borrowed(place)),
                ..WrittenFolder::default()
            },
            At::Disk { id, root, way } => WrittenFolder {
                at: None,
                disk: Some(id.into()),
                root: Some(Cow::Borrowed(root)),
                way: way.into(),
            },
        }
    }

    fn way(&self) -> &[String] {
        &self.way
    }

    /// Where the folder is, or `None` when this says it in no way or in both.
    fn read(self) -> Option<At> {
        match (self.at, self.disk, self.root) {
            (Some(place), None, None) if self.way.is_empty() => {
                Some(At::Folder(place.into_owned()))
            }
            (None, Some(id), Some(root)) if is_disk_id(&id) => Some(At::Disk {
                id: id.into_owned(),
                root: root.into_owned(),
                way: self.way.into_owned(),
            }),
            _ => None,
        }
    }
}

impl<'a> WrittenLabels<'a> {
    pub(crate) fn of(backup: &'a Backup) -> WrittenLabels<'a> {
        let labels = &backup.labels;
        let items = labels
            .folders
            .iter()
            .enumerate()
            .flat_map(|(within, folder)| {
                folder.items.iter().map(move |worn| WrittenWorn {
                    within,
                    name: Cow::from(&worn.name),
                    dir: worn.dir,
                    label: worn.label.as_deref().map(Cow::from),
                    tags: Cow::from(&worn.tags),
                })
            });
        WrittenLabels {
            names: labels
                .names
                .iter()
                .map(|(key, name)| (Cow::from(key), Cow::from(name)))
                .collect(),
            tags: labels.tags.iter().map(Cow::from).collect(),
            folders: labels
                .folders
                .iter()
                .map(|folder| WrittenFolder::of(&folder.at))
                .collect(),
            items: items.collect(),
        }
    }

    /// The labels, or `None` when a folder is nowhere, an item in no folder, or a tag none of the list.
    pub(crate) fn read(self) -> Option<crate::Labels> {
        let empty = |folder: WrittenFolder<'_>| {
            Some(Labelled {
                at: folder.read()?,
                items: Vec::new(),
            })
        };
        let mut folders: Vec<Labelled> =
            self.folders.into_iter().map(empty).collect::<Option<_>>()?;
        for worn in self.items {
            let is_one = |&tag: &u16| usize::from(tag) < self.tags.len();
            if !worn.tags.iter().all(is_one) {
                return None;
            }
            folders.get_mut(worn.within)?.items.push(Worn {
                name: worn.name.into_owned(),
                dir: worn.dir,
                label: worn.label.map(Cow::into_owned),
                tags: worn.tags.into_owned(),
            });
        }
        let names = self.names.into_iter();
        Some(crate::Labels {
            names: names
                .map(|(key, name)| (key.into_owned(), name.into_owned()))
                .collect(),
            tags: self.tags.into_iter().map(Cow::into_owned).collect(),
            folders,
        })
    }
}
