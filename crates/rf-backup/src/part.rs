//! What a backup holds.
//!
//! The names of files, folders, servers, collections and tags are the user's: a `Debug` of these types
//! says how many there are and never what they are.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::place::Place;

/// The most items with a label or a tag in a backup.
pub const MOST_LABELLED: usize = 100_000;
/// The most tags on one item.
pub const MOST_TAGS: usize = 50;
/// The most different tags in a backup.
pub const MOST_KINDS: usize = 1_000;
/// The most items in all the collections of a backup.
pub const MOST_LISTED: usize = 50_000;
/// The most characters the ID of a disk has.
const LONGEST_DISK_ID: usize = 200;

/// What is chosen by itself as a backup is made, and again as it is restored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Part {
    /// The settings that are in no other part.
    Settings,
    /// The theme and the size of the text.
    Look,
    /// The windows and their tabs.
    Session,
    Favorites,
    /// How single folders are shown.
    Views,
    /// The rules for names that were kept.
    Presets,
    Collections,
    /// Labels and tags.
    Labels,
}

impl Part {
    /// Every part, in the order of a backup.
    pub const ALL: [Part; 8] = [
        Part::Settings,
        Part::Look,
        Part::Session,
        Part::Favorites,
        Part::Views,
        Part::Presets,
        Part::Collections,
        Part::Labels,
    ];

    /// Its name in the manifest.
    pub fn id(self) -> &'static str {
        match self {
            Part::Settings => "settings",
            Part::Look => "look",
            Part::Session => "session",
            Part::Favorites => "favorites",
            Part::Views => "views",
            Part::Presets => "presets",
            Part::Collections => "collections",
            Part::Labels => "labels",
        }
    }

    /// Whether it is in the settings' text ([`Backup::settings`]) rather than in a list of its own.
    pub fn is_in_settings(self) -> bool {
        !matches!(self, Part::Collections | Part::Labels)
    }
}

/// The system of a computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum System {
    Windows,
    MacOs,
    Linux,
}

/// What a backup says of itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    /// The format of the backup. [`write`](crate::write) gives its own, whatever is here.
    pub format: u32,
    /// The version of the settings in it.
    pub settings: u32,
    /// The version of the app that made it, or nothing when it says none that looks like one.
    pub app: String,
    /// The system it was made on.
    pub system: System,
    /// When it was made, in seconds from 1970: between then and the end of the year 9999.
    pub made: i64,
    /// What is in it, in the order of [`Part::ALL`] and each once.
    pub parts: Vec<Part>,
}

/// A whole backup.
#[derive(Clone, PartialEq, Eq)]
pub struct Backup {
    pub manifest: Manifest,
    /// The settings as TOML, their paths each the text of a [`Place`]. There when a part of the
    /// manifest [is in them](Part::is_in_settings).
    pub settings: Option<String>,
    /// The user's own theme, with [`Part::Look`] alone.
    pub theme: Option<String>,
    pub collections: Vec<Collection>,
    pub labels: Labels,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Collection {
    pub name: String,
    pub items: Vec<Item>,
}

/// A file or a folder in a collection.
#[derive(Clone, PartialEq, Eq)]
pub struct Item {
    pub at: Place,
    pub dir: bool,
}

/// Labels and tags.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Labels {
    /// The names the user gave to labels, by their keys.
    pub names: BTreeMap<String, String>,
    /// The different tags. An item has the numbers of its own: there can be five million on all items
    /// together, and as texts they would take hundreds of megabytes.
    pub tags: Vec<String>,
    pub folders: Vec<Labelled>,
}

impl Labels {
    /// The tags of `worn`, which is one of the items of these.
    pub fn tags_of<'a>(&'a self, worn: &'a Worn) -> impl Iterator<Item = &'a str> {
        let tags = worn.tags.iter();
        tags.filter_map(|&tag| self.tags.get(usize::from(tag)).map(String::as_str))
    }
}

/// The items of one folder that have a label or a tag.
#[derive(Clone, PartialEq, Eq)]
pub struct Labelled {
    pub at: At,
    pub items: Vec<Worn>,
}

/// A folder by its path, or by the disk that holds it, which takes another letter elsewhere.
#[derive(Clone, PartialEq, Eq)]
pub enum At {
    Folder(Place),
    Disk {
        /// The ID of the disk ([`is_disk_id`]), which means something on the same system alone.
        id: String,
        /// Where it was mounted.
        root: Place,
        /// The names from there to the folder.
        way: Vec<String>,
    },
}

/// An item with the label and the tags it wears.
#[derive(Clone, PartialEq, Eq)]
pub struct Worn {
    pub name: String,
    pub dir: bool,
    pub label: Option<String>,
    /// The numbers of its tags in [`Labels::tags`], from 0 on.
    pub tags: Vec<u16>,
}

/// Whether `id` can be that of a disk in a backup: one with any other is not written, and not read.
pub fn is_disk_id(id: &str) -> bool {
    !id.is_empty() && id.chars().count() <= LONGEST_DISK_ID && !id.contains(char::is_control)
}

impl fmt::Debug for Backup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Backup")
            .field("manifest", &self.manifest)
            .field("settings", &self.settings.as_ref().map(String::len))
            .field("theme", &self.theme.as_ref().map(String::len))
            .field("collections", &self.collections)
            .field("labels", &self.labels)
            .finish()
    }
}

impl fmt::Debug for Collection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Collection({} items)", self.items.len())
    }
}

impl fmt::Debug for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Item")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Labels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let items: usize = self.folders.iter().map(|folder| folder.items.len()).sum();
        f.debug_struct("Labels")
            .field("names", &self.names.len())
            .field("tags", &self.tags.len())
            .field("folders", &self.folders.len())
            .field("items", &items)
            .finish()
    }
}

impl fmt::Debug for Labelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Labelled({:?}, {} items)", self.at, self.items.len())
    }
}

impl fmt::Debug for At {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            At::Folder(_) => "Folder",
            At::Disk { .. } => "Disk",
        })
    }
}

impl fmt::Debug for Worn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Worn")
            .field("dir", &self.dir)
            .field("labelled", &self.label.is_some())
            .field("tags", &self.tags.len())
            .finish_non_exhaustive()
    }
}
