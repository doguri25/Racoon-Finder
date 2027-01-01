//! What a tab knows of what is in its files (NAV-07), for the columns that show it and for an order
//! by it.
//!
//! The files are read away from the tab (`controller/told.rs`), those of the rows on screen for a
//! column that shows, and all of the folder for an order. The rows stay in the order they have until
//! each of those that nothing was known of when the order was chosen was read, so that nothing moves
//! under the pointer meanwhile, and are sorted once. A file that comes or changes later holds
//! nothing up: it is last, or where it was, until it is read. Only files of a disk are read: not
//! those in an archive, the trash or another place.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};

use rf_vfs::SortSpec;

use crate::facts::{Known, Stamp, Told};
use crate::state::ViewMode;

use super::{LoadStatus, Row, Tab, next_generation};

/// The files an order needs that are still to be read.
#[derive(Debug, Default)]
pub(super) struct Gathering {
    /// The order they are for, once its files were looked at.
    sort: Option<SortSpec>,
    /// It was seen which files are missing since the rows changed last.
    seen: bool,
    /// Those that are still to be read, by the names of their rows.
    left: HashMap<OsString, Left>,
    /// How many of them the order waits for, and how many it did at first.
    held: usize,
    of: usize,
    /// Another number whenever other files are to be read.
    serial: u64,
}

/// A file that is still to be read.
#[derive(Debug)]
struct Left {
    stamp: Stamp,
    /// The order waits for it. Any answer ends that, also one from before the file changed: one that
    /// is being written has another state at every look.
    holds: bool,
}

impl Gathering {
    /// The rows changed: it is to be seen again which files are missing.
    pub(super) fn look_again(&mut self) {
        self.seen = false;
    }

    /// `missing` are the files that are to be read now. When they are the first of an order, it
    /// waits for those of which nothing is `known`.
    fn need(&mut self, missing: &[Row], first: bool, known: &Known) {
        let before = std::mem::take(&mut self.left);
        let holds = |row: &Row| {
            if first {
                known.of(row).is_none()
            } else {
                before.get(&row.name).is_some_and(|left| left.holds)
            }
        };
        let left = missing.iter().map(|row| {
            let left = Left {
                stamp: Stamp::of(row),
                holds: holds(row),
            };
            (row.name.clone(), left)
        });
        self.left = left.collect();
        self.held = self.left.values().filter(|left| left.holds).count();
        if first {
            self.of = self.held;
        }
        let was_left = |(name, left): (&OsString, &Left)| {
            before.get(name).is_some_and(|was| was.stamp == left.stamp)
        };
        if self.left.len() != before.len() || !self.left.iter().all(was_left) {
            self.serial = next_generation();
        }
    }

    /// The file called `name` was read when it was as `stamp` says.
    fn was_read(&mut self, name: &OsStr, stamp: Stamp) {
        let Some(left) = self.left.get_mut(name) else {
            return;
        };
        if std::mem::take(&mut left.holds) {
            self.held -= 1;
        }
        if left.stamp == stamp {
            self.left.remove(name);
        }
    }
}

impl Tab {
    /// What is known of what is in the files of the rows.
    pub fn known(&self) -> &Known {
        &self.aside.known
    }

    /// Sees which files the order of the view needs; whether it waits for any.
    pub(super) fn gather(&mut self) -> bool {
        let sort = self.order();
        let is_listed = self.status == LoadStatus::Ready && !self.walking();
        if !sort.needs_facts() || !is_listed {
            self.gathering = Gathering::default();
            return false;
        }
        let first = self.gathering.sort.replace(sort) != Some(sort);
        if !std::mem::replace(&mut self.gathering.seen, true) || first {
            let missing = if self.disk_folder().is_some() {
                let filter = self.shown_filter();
                let rows = self.all.iter().filter(|row| filter.is_visible(row));
                self.aside.known.missing(rows)
            } else {
                Vec::new()
            };
            self.gathering.need(&missing, first, &self.aside.known);
        }
        self.gathering.held > 0
    }

    /// How many of how many files were read, while the order of the view waits for them.
    pub fn reading(&self) -> Option<(usize, usize)> {
        let Gathering { held, of, .. } = self.gathering;
        (held > 0).then(|| (of - held, of))
    }

    /// The number of what [`Tab::to_read`] gives: another one, and other files are to be read. 0 for
    /// nothing.
    pub fn reading_number(&self) -> u64 {
        if self.gathering.left.is_empty() {
            0
        } else {
            self.gathering.serial
        }
    }

    /// The files the order of the view needs that are still to be read, as the rows lie.
    pub fn to_read(&self) -> Vec<Row> {
        let left = &self.gathering.left;
        let rows = self.all.iter().filter(|row| left.contains_key(&row.name));
        rows.cloned().collect()
    }

    /// The files of the rows `first..=last` of the screen that were not read yet, when a column
    /// shows what is in them.
    pub fn unread_on_screen(&self, first: usize, last: usize) -> Vec<Row> {
        let shows = self.view.mode == ViewMode::Details
            && self.view.columns.iter().any(|it| it.column.needs_facts());
        if !shows || last < first || self.disk_folder().is_none() {
            return Vec::new();
        }
        let rows = self.visible.iter().skip(first).take(last - first + 1);
        self.aside.known.missing(rows)
    }

    /// What is known of the tags of the rows.
    pub fn tagged(&self) -> &Known {
        &self.tagged
    }

    /// The items of the rows `first..=last` of the screen whose tags were not read yet, or may be
    /// others now.
    pub fn untagged_on_screen(&self, first: usize, last: usize) -> Vec<Row> {
        if last < first || self.disk_folder().is_none() {
            return Vec::new();
        }
        let rows = self.visible.iter().skip(first).take(last - first + 1);
        self.tagged.unasked(rows)
    }

    /// Takes the tags of items of the listing `generation`. `false`, and no change, for those of
    /// another one.
    pub fn learn_tags(&mut self, generation: u64, told: Vec<Told>) -> bool {
        if generation != self.generation || told.is_empty() {
            return false;
        }
        self.tagged.learn(told);
        self.tagged.forget_others(&self.all);
        true
    }

    /// Takes what the files of the listing `generation` said. `false`, and no change, for those of
    /// another one.
    pub fn learn(&mut self, generation: u64, told: Vec<Told>) -> bool {
        if generation != self.generation || told.is_empty() {
            return false;
        }
        for one in &told {
            self.gathering.was_read(&one.name, one.stamp);
        }
        self.aside.known.learn(told);
        self.aside.known.forget_others(&self.all);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use rf_core::{Entry, EntryKind, Facts, VPath};
    use rf_vfs::{Change, SortBy, SortKey, SortOrder, SortSpec, VisibilityFilter};

    use super::super::{INLINE_SORT_ROWS, shared};
    use super::*;

    fn song(name: &str) -> Entry {
        let mut entry = Entry::new(name, EntryKind::File);
        entry.size = 1000;
        entry
    }

    fn by(key: SortKey) -> SortSpec {
        SortSpec {
            primary: SortBy {
                key,
                order: SortOrder::Ascending,
            },
            ..SortSpec::default()
        }
    }

    /// A tab that shows `entries`, in the order of their names.
    fn tab(entries: Vec<Entry>) -> Tab {
        let folder = if cfg!(windows) {
            r"C:\음악"
        } else {
            "/음악"
        };
        let (mut tab, request) = Tab::new(
            VPath::local(folder).expect("a path"),
            SortSpec::default(),
            VisibilityFilter::default(),
        );
        tab.apply_batch(request.generation, entries);
        assert!(tab.finish(request.generation, Ok(())));
        tab
    }

    fn says(row: &Entry, seconds: u64) -> Told {
        Told {
            name: row.name.clone(),
            stamp: Stamp::of(row),
            facts: Arc::new(Facts {
                length: Some(Duration::from_secs(seconds)),
                ..Facts::default()
            }),
        }
    }

    fn names(tab: &Tab) -> Vec<&str> {
        let names = tab.visible().iter().map(|row| row.name.to_str());
        names.map(|name| name.expect("a plain name")).collect()
    }

    fn learn(tab: &mut Tab, told: Vec<Told>) {
        let generation = tab.generation();
        assert!(tab.learn(generation, told));
        assert_eq!(tab.take_sort_request(), None);
    }

    #[test]
    fn the_rows_stay_until_all_is_read_and_then_sort_once() {
        let entries = ["a.mp3", "b.mp3", "c.mp3", "글.txt"].map(song);
        let mut tab = tab(entries.to_vec());
        let [a, b, c, _] = entries;
        assert_eq!((tab.reading(), tab.reading_number()), (None, 0));
        tab.set_sort(SortKey::Length);
        assert_eq!(tab.take_sort_request(), None);
        // The text says nothing of itself, and is not asked.
        assert_eq!(tab.reading(), Some((0, 3)));
        assert_eq!(tab.to_read(), shared([a.clone(), b.clone(), c.clone()]));
        let number = tab.reading_number();
        learn(&mut tab, vec![says(&a, 30), says(&b, 10)]);
        assert_eq!(tab.reading(), Some((2, 3)));
        assert_eq!(tab.reading_number(), number, "nothing else is to be read");
        assert_eq!(names(&tab), ["a.mp3", "b.mp3", "c.mp3", "글.txt"]);
        learn(&mut tab, vec![says(&c, 20)]);
        assert_eq!((tab.reading(), tab.reading_number()), (None, 0));
        // What says nothing is last, whichever way it is sorted.
        assert_eq!(names(&tab), ["b.mp3", "c.mp3", "a.mp3", "글.txt"]);
        tab.set_sort(SortKey::Length);
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(names(&tab), ["a.mp3", "c.mp3", "b.mp3", "글.txt"]);
        // Listed again, all of it is known, and the list comes in its order.
        let request = tab.reload();
        assert_eq!(request.aside.known, *tab.known());
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(tab.reading(), None);
        assert!(tab.apply_sorted(request.generation, vec![a, c, b]));
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(names(&tab), ["a.mp3", "c.mp3", "b.mp3"]);
        // In another folder nothing is.
        tab.navigate(VPath::parse("shell://computer").expect("a place"));
        assert_ne!(request.aside.known, *tab.known());
    }

    #[test]
    fn a_file_that_comes_or_changes_is_read_and_takes_its_place() {
        let entries = ["a.mp3", "b.mp3", "c.mp3"].map(song);
        let mut tab = tab(entries.to_vec());
        tab.set_sort(SortKey::Length);
        assert_eq!(tab.take_sort_request(), None);
        let told = entries.iter().zip([30, 10, 20]);
        let told = told.map(|(row, seconds)| says(row, seconds)).collect();
        learn(&mut tab, told);
        assert_eq!(names(&tab), ["b.mp3", "c.mp3", "a.mp3"]);
        let change = |tab: &mut Tab, change| {
            let generation = tab.generation();
            assert!(tab.apply_changes(generation, vec![change]));
            assert_eq!(tab.take_sort_request(), None);
        };
        let new = song("d.mp3");
        change(&mut tab, Change::Upsert(new.clone()));
        assert_eq!(tab.to_read(), shared([new.clone()]), "the others are known");
        assert_eq!(names(&tab), ["b.mp3", "c.mp3", "a.mp3", "d.mp3"]);
        learn(&mut tab, vec![says(&new, 15)]);
        assert_eq!(names(&tab), ["b.mp3", "d.mp3", "c.mp3", "a.mp3"]);
        // One that is written on stays where it is until it says something else.
        let mut longer = song("b.mp3");
        longer.size = 5000;
        change(&mut tab, Change::Upsert(longer.clone()));
        assert_eq!(names(&tab), ["b.mp3", "d.mp3", "c.mp3", "a.mp3"]);
        assert_eq!(tab.to_read(), shared([longer.clone()]));
        // What was read of it before it changed is not all that is to be known.
        learn(&mut tab, vec![says(&song("b.mp3"), 10)]);
        assert_eq!(tab.reading(), None, "nothing waits for it");
        assert_eq!(tab.to_read(), shared([longer.clone()]));
        learn(&mut tab, vec![says(&longer, 60)]);
        assert_eq!(names(&tab), ["d.mp3", "c.mp3", "a.mp3", "b.mp3"]);
        // One that is renamed is known.
        let (from, to) = ("c.mp3".into(), song("z.mp3"));
        change(&mut tab, Change::Renamed { from, to });
        assert_eq!(tab.reading(), None);
        assert_eq!(names(&tab), ["d.mp3", "z.mp3", "a.mp3", "b.mp3"]);
    }

    #[test]
    fn files_that_keep_coming_and_changing_hold_no_order_up() {
        let entries = ["a.mp3", "b.mp3", "c.mp3"].map(song);
        let mut tab = tab(entries.to_vec());
        tab.set_sort(SortKey::Length);
        assert_eq!(tab.take_sort_request(), None);
        let written = |size: u64| {
            let mut entry = song("d.mp3");
            entry.size = size;
            entry
        };
        let change = |tab: &mut Tab, size: u64| {
            let generation = tab.generation();
            assert!(tab.apply_changes(generation, vec![Change::Upsert(written(size))]));
            assert_eq!(tab.take_sort_request(), None);
        };
        // It comes while the others are read, and is another one at every look.
        change(&mut tab, 1);
        assert_eq!(tab.reading(), Some((0, 3)), "it came later");
        assert_eq!(tab.to_read().len(), 4);
        let told = entries.iter().zip([30, 10, 20]);
        let told = told.map(|(row, seconds)| says(row, seconds)).collect();
        learn(&mut tab, told);
        assert_eq!(names(&tab), ["b.mp3", "c.mp3", "a.mp3", "d.mp3"]);
        // The other way round: what is known of it is of a moment ago, and that will do.
        change(&mut tab, 2);
        tab.set_sort(SortKey::Length);
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(tab.reading(), Some((0, 1)));
        change(&mut tab, 3);
        learn(&mut tab, vec![says(&written(2), 15)]);
        assert_eq!(names(&tab), ["a.mp3", "c.mp3", "d.mp3", "b.mp3"]);
        assert_eq!(tab.to_read(), shared([written(3)]), "it is read again");
        tab.set_sort(SortKey::Length);
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(names(&tab), ["b.mp3", "d.mp3", "c.mp3", "a.mp3"]);
        // One that goes away is not waited for.
        tab.set_sort(SortKey::Name);
        change(&mut tab, 4);
        let new = song("e.mp3");
        let generation = tab.generation();
        assert!(tab.apply_changes(generation, vec![Change::Upsert(new)]));
        tab.set_sort(SortKey::Length);
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(tab.reading(), Some((0, 1)));
        assert!(tab.apply_changes(generation, vec![Change::Removed("e.mp3".into())]));
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(tab.reading(), None);
        assert_eq!(names(&tab), ["b.mp3", "d.mp3", "c.mp3", "a.mp3"]);
    }

    #[test]
    fn hidden_files_and_those_in_other_places_are_not_waited_for() {
        let mut hidden = song("숨은.mp3");
        hidden.attributes |= rf_core::Attributes::HIDDEN;
        let mut tab = tab(vec![song("a.mp3"), hidden.clone()]);
        tab.set_sort(SortKey::Artist);
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(tab.reading(), Some((0, 1)));
        learn(&mut tab, vec![says(&song("a.mp3"), 1)]);
        assert_eq!(tab.reading(), None);
        tab.set_show_hidden(true);
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(tab.to_read(), shared([hidden]));
        // Another order waits for nothing.
        tab.set_sort(SortKey::Size);
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(tab.reading(), None);

        let (mut tab, request) = Tab::new(
            VPath::parse("shell://recyclebin").expect("a place"),
            by(SortKey::Length),
            VisibilityFilter::default(),
        );
        assert!(tab.apply_sorted(request.generation, vec![song("a.mp3")]));
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(tab.reading(), None);
    }

    #[test]
    fn a_long_list_waits_for_its_files_and_then_for_the_worker() {
        let count = INLINE_SORT_ROWS + 1;
        let entries: Vec<Entry> = (0..count).map(|i| song(&format!("{i:05}.mp3"))).collect();
        let mut tab = tab(entries.clone());
        tab.set_sort(SortKey::Length);
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(tab.reading(), Some((0, count)));
        let length = |i: usize| u64::try_from(count - i).expect("a few");
        let told = |rows: std::ops::Range<usize>| -> Vec<Told> {
            rows.map(|i| says(&entries[i], length(i))).collect()
        };
        learn(&mut tab, told(0..10));
        let generation = tab.generation();
        assert!(tab.learn(generation, told(10..count)));
        let request = tab.take_sort_request().expect("a worker's");
        assert_eq!(tab.take_sort_request(), None, "once");
        // While it sorts, one of them changes: the worker's order is not the last.
        let mut first = entries[0].clone();
        first.size = 1;
        let changes = vec![Change::Upsert(first.clone())];
        assert!(tab.apply_changes(generation, changes));
        assert!(tab.apply_sort(request.run()));
        assert_eq!(tab.take_sort_request(), None, "it shows what it knows");
        assert_eq!(names(&tab)[0], "02000.mp3");
        assert!(tab.learn(generation, vec![says(&first, 0)]));
        let request = tab.take_sort_request().expect("once more");
        assert!(tab.apply_sort(request.run()));
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(names(&tab)[..2], ["00000.mp3", "02000.mp3"]);
        // A worker that fails is not asked again.
        tab.set_sort(SortKey::Length);
        let request = tab.take_sort_request().expect("the other way");
        assert!(tab.sort_failed(generation, request.serial));
        assert_eq!(tab.take_sort_request(), None);
    }

    #[test]
    fn what_comes_for_another_folder_is_dropped() {
        let entries = vec![song("a.mp3")];
        let mut tab = tab(entries.clone());
        let last = tab.generation();
        tab.reload();
        assert!(!tab.learn(last, vec![says(&entries[0], 5)]));
        assert_eq!(tab.known().times(), 0);
    }
}
