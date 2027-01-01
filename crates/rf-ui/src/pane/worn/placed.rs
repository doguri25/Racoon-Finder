//! What the rows of a list wore when they were put in an order that looks at it. That order holds on to it: a
//! row whose label changes stays where it is, and one that comes finds its place among the others by what those
//! went by, not by what they wear now.
//!
//! What came with its file is no change of the user's: the row may have shown before its label was known, and
//! goes to its place then ([`crate::stickers::came`]).

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::sync::Arc;

use rf_core::{Entry, Facts};
use rf_vfs::{Beside, Change};

use super::super::{Aside, Row, Tab, merge_changes};
use super::{Worn, label_number, tags_text};
use crate::stickers::Sticker;

/// See the module's documentation. By default they wore nothing.
#[derive(Clone, Default)]
pub(in crate::pane) struct Placed {
    /// What they wore when all of them were put in order.
    worn: Worn,
    /// What those wore that came to their places since, where that is something else.
    since: HashMap<OsString, Option<Sticker>>,
    by: By,
    /// How many disks that the rows may be on were not seen then: of more that were seen since, the rows wear
    /// something new.
    unseen: usize,
    /// When something came last of what is in its place ([`Came::last`](crate::stickers::came::Came::last)).
    came: u64,
}

/// Whether that is known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum By {
    #[default]
    Known,
    /// It is what a worker still makes of this content of the store.
    Awaited(u64),
    /// Nobody can tell any more.
    Unknown,
}

/// What the items wear, and how they are called, is not for the log.
impl fmt::Debug for Placed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Placed")
            .field("by", &self.by)
            .finish_non_exhaustive()
    }
}

impl Placed {
    /// They are put in order by `worn`.
    pub(in crate::pane) fn by(worn: &Worn) -> Placed {
        Placed {
            worn: worn.clone(),
            unseen: worn.unseen,
            came: worn.came.last(),
            ..Placed::default()
        }
    }

    /// They are put in order by what is made of the content `serial` of the store, which the tab waits for too.
    pub(super) fn awaited(serial: u64, unseen: usize, came: u64) -> Placed {
        Placed {
            by: By::Awaited(serial),
            unseen,
            came,
            ..Placed::default()
        }
    }

    /// What the row `entry` wore when it came to its place.
    fn of(&self, entry: &Entry) -> Option<&Sticker> {
        match self.since.get(&entry.name) {
            Some(wore) => wore.as_ref(),
            None => self.worn.of(entry),
        }
    }

    /// What tells where the rows are, with what is known `aside` of the rest.
    pub(in crate::pane) fn beside<'a>(&'a self, aside: &'a Aside) -> impl Beside + 'a {
        Wore {
            placed: self,
            aside,
        }
    }

    /// The rows called `gone` go, and `arrived` come to their places by what they wear of `worn`.
    pub(in crate::pane) fn change(
        &mut self,
        gone: &HashSet<OsString>,
        arrived: &[Row],
        worn: &Worn,
    ) {
        if self.by != By::Known {
            if !arrived.is_empty() {
                self.by = By::Unknown;
            }
            return;
        }
        for name in gone {
            self.since.remove(name);
        }
        for row in arrived {
            let wears = worn.of(row);
            if self.worn.of(row) != wears {
                self.since.insert(row.name.clone(), wears.cloned());
            }
        }
    }

    /// The rows wear `worn` from now on, which is made of the content `serial` of the store.
    pub(super) fn hear(&mut self, worn: &Worn, serial: Option<u64>) {
        // What is known of disks may be read after the rows, and the disks be seen only then.
        self.unseen = self.unseen.max(worn.unseen);
        if serial.is_some_and(|serial| self.by == By::Awaited(serial)) {
            self.worn = worn.clone();
            self.by = By::Known;
        }
    }

    /// Whether all the rows, which wear `worn` now, are to be put in order once more: a disk was seen since, or
    /// it is not known what they are in order by, or what came with its file.
    pub(super) fn is_over(&self, worn: &Worn) -> bool {
        self.by != By::Known || worn.unseen < self.unseen || worn.came.since(self.came).is_none()
    }

    /// The rows, which wear `worn`, stay as they are: nobody could put them in order once more.
    pub(in crate::pane) fn settle(&mut self, worn: &Worn) {
        self.unseen = worn.unseen;
        self.came = worn.came.last();
        if self.by != By::Known {
            *self = Placed::by(worn);
        }
    }
}

/// See [`Placed::beside`].
struct Wore<'a> {
    placed: &'a Placed,
    aside: &'a Aside,
}

impl Beside for Wore<'_> {
    fn facts(&self, entry: &Entry) -> Option<Arc<Facts>> {
        self.aside.facts(entry)
    }

    fn folder_size(&self, entry: &Entry) -> Option<u64> {
        self.aside.folder_size(entry)
    }

    fn label(&self, entry: &Entry) -> Option<u8> {
        label_number(self.placed.of(entry))
    }

    fn tags(&self, entry: &Entry) -> Option<Arc<str>> {
        tags_text(self.placed.of(entry))
    }
}

impl Tab {
    /// The rows are in the order `shown_sort` by `placed` from now on.
    pub(in crate::pane) fn place_by(&mut self, placed: Placed) {
        // No other order looks at it.
        let is_by_it = self.shown_sort.needs_labels();
        self.placed = if is_by_it { placed } else { Placed::default() };
    }

    /// Puts the rows in their places whose labels and tags came there with the files since the rows were put in
    /// order. One that wears nothing any more stays: its file has gone, and the row goes too. Whether any row
    /// has another place now.
    pub(in crate::pane) fn place_arrived(&mut self) -> bool {
        if !self.shown_sort.needs_labels() || self.placed.by != By::Known {
            return false;
        }
        let worn = &self.aside.worn;
        let Some(places) = worn.came.since(self.placed.came) else {
            return false;
        };
        let names: HashSet<OsString> = places.filter_map(|place| self.name_of(place)).collect();
        self.placed.came = self.placed.came.max(worn.came.last());
        if names.is_empty() {
            return false;
        }
        let has_come = |row: &&Row| {
            names.contains(&row.name) && {
                let wears = worn.of(row);
                wears.is_some() && wears != self.placed.of(row)
            }
        };
        let rows = self.all.iter().filter(has_come);
        let changes: Vec<Change> = rows.map(|row| Change::Upsert(Entry::clone(row))).collect();
        if changes.is_empty() {
            return false;
        }
        let (sort, placed) = (self.shown_sort, &mut self.placed);
        merge_changes(&mut self.all, changes, sort, placed, &self.aside);
        true
    }
}
