//! What is in the files of the lists (NAV-07) on the controller's side: who reads it, and when.
//!
//! Each pane has a [`FactsPool`] of its own while its list shows a column of what is in the files
//! that are not read yet, or waits for them to be sorted by it; for any other list no thread
//! starts. What a pane needs is seen at most every [`FACTS_BATCH`]: after a scroll of 자세히
//! ([`Controller::visible_range`]) and after every redraw (another folder, other rows, another
//! column, another order). The rows that went by in a fast scroll are not read. What was read is
//! taken every [`FACTS_HARVEST`] while a pool works, and goes to the tab when it still shows that
//! listing. A pool is of one listing: it goes, and what it reads is stopped, when the pane shows
//! another or needs nothing more.
//!
//! The tags that Finder gave the items (MACX-04) are read the same way, by pools of their own: of
//! the rows on screen alone, in every view. Where the system has no tags nothing is read.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::Duration;

use rf_vfs::Vfs;
use slint::TimerMode;

use super::{Controller, with};
use crate::facts::{FactsPool, ReadFacts, Told, read_facts, read_tags};
use crate::pane::{Row, Tab};
use crate::state::{LEFT, RIGHT, ViewMode};

/// How long the controller gathers the changes of what shows before it asks the pools.
pub const FACTS_BATCH: Duration = Duration::from_millis(100);
/// How often it takes what the pools read while they work.
pub const FACTS_HARVEST: Duration = Duration::from_millis(200);
/// The same for the tags, which are read at once.
pub const TAGS_HARVEST: Duration = Duration::from_millis(50);
/// The rows a pane is taken to show before its list has told which ones it does.
const FIRST_SCREEN: usize = 64;

/// What the controller reads the files of the lists with.
pub(super) struct FactsReader {
    /// What is in the files.
    files: Reads,
    /// The tags of the items.
    tags: Reads,
    /// The first and the last row each pane shows, as its list last told.
    ranges: [Cell<Option<(usize, usize)>>; 2],
    batch: slint::Timer,
}

/// One thing that is read of the items of the lists.
struct Reads {
    /// `None` where there is nothing to read.
    read: RefCell<Option<ReadFacts>>,
    /// What is read for each pane.
    panes: [RefCell<Option<Reading>>; 2],
    harvest: slint::Timer,
}

/// What is read for the list of a pane.
struct Reading {
    generation: u64,
    pool: FactsPool,
    /// The rows on screen it was last asked for, and the number of those an order waits for.
    sight: Vec<Row>,
    number: u64,
}

impl Reads {
    fn new(read: Option<ReadFacts>) -> Reads {
        Reads {
            read: RefCell::new(read),
            panes: [RefCell::new(None), RefCell::new(None)],
            harvest: slint::Timer::default(),
        }
    }

    /// Reads for pane `side`, which shows `tab`, the rows on screen `sight` first, and those that an
    /// order waits for, whose number is `number` ([`Tab::reading_number`]).
    fn follow(&self, side: usize, tab: &Tab, sight: Vec<Row>, number: u64) {
        let mut reading = self.panes[side].borrow_mut();
        let read = self.read.borrow();
        let Some(read) = read.as_ref().filter(|_| !sight.is_empty() || number != 0) else {
            *reading = None;
            return;
        };
        if reading
            .as_ref()
            .is_some_and(|reading| reading.generation != tab.generation())
        {
            *reading = None;
        }
        if reading.is_none() {
            let pool = FactsPool::new(tab.paths(), read);
            // With all the threads held by a drive that does not answer, what is only to be shown is
            // asked for again as the list is drawn anew. An order does not wait that long.
            if pool.nobody_reads() && number == 0 {
                return;
            }
            *reading = Some(Reading {
                generation: tab.generation(),
                pool,
                sight: Vec::new(),
                number: 0,
            });
        }
        let Some(reading) = reading.as_mut() else {
            return;
        };
        if reading.sight != sight {
            reading.pool.sight(sight.clone());
            reading.sight = sight;
        }
        if reading.number != number {
            reading.pool.rest(tab.to_read());
            reading.number = number;
        }
    }

    fn is_reading(&self) -> bool {
        self.panes.iter().any(|pane| pane.borrow().is_some())
    }

    /// What was read for pane `side` since the last call, and of which listing.
    fn take_ready(&self, side: usize) -> Option<(u64, Vec<Told>)> {
        let mut reading = self.panes[side].borrow_mut();
        let reading = reading.as_mut()?;
        let told = reading.pool.take_ready();
        if told.is_empty() {
            return None;
        }
        // Those that changed while they were read are asked for once more.
        reading.sight.clear();
        Some((reading.generation, told))
    }

    /// Has `take` called every `period` while something is read.
    fn harvest(&self, period: Duration, take: impl FnMut() + 'static) {
        if !self.is_reading() {
            self.harvest.stop();
        } else if !self.harvest.running() {
            self.harvest.start(TimerMode::Repeated, period, take);
        }
    }
}

impl FactsReader {
    pub(super) fn new() -> FactsReader {
        let vfs = Vfs::with_local();
        let tags = rf_platform::tags::SUPPORTED.then(|| Arc::new(read_tags) as ReadFacts);
        FactsReader {
            files: Reads::new(Some(Arc::new(move |path, cancel| {
                read_facts(&vfs, path, cancel)
            }))),
            tags: Reads::new(tags),
            ranges: [Cell::new(None), Cell::new(None)],
            batch: slint::Timer::default(),
        }
    }

    /// The list of pane `side` shows the rows `first..=last` now (the empty range: none).
    pub(super) fn shows(&self, side: usize, first: usize, last: usize) {
        self.ranges[side].set(Some((first, last)));
    }

    /// Reads for pane `side` what `tab`, which it shows, needs.
    fn follow(&self, side: usize, tab: &Tab) {
        let (first, last) = self.ranges[side].get().unwrap_or((0, FIRST_SCREEN - 1));
        let sight = if tab.view().mode == ViewMode::Details {
            tab.unread_on_screen(first, last)
        } else {
            Vec::new()
        };
        self.files.follow(side, tab, sight, tab.reading_number());
        if self.tags.read.borrow().is_some() {
            let sight = tab.untagged_on_screen(first, last);
            self.tags.follow(side, tab, sight, 0);
        }
    }

    /// Reads nothing for pane `side`, which does not show.
    fn let_go(&self, side: usize) {
        for reads in [&self.files, &self.tags] {
            reads.panes[side].take();
        }
    }
}

impl std::fmt::Debug for FactsReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FactsReader")
            .field("files", &self.files.is_reading())
            .field("tags", &self.tags.is_reading())
            .finish_non_exhaustive()
    }
}

impl Controller {
    /// Sees [`FACTS_BATCH`] from now what the lists need of what is in their files, unless that is
    /// to be seen already.
    pub(super) fn schedule_facts(&self) {
        let id = self.id;
        if !self.facts.batch.running() {
            let batch = &self.facts.batch;
            batch.start(TimerMode::SingleShot, FACTS_BATCH, move || {
                with(id, Controller::ask_facts);
            });
        }
    }

    /// Hands each pane's pool the files its list needs, and starts or drops the pools.
    fn ask_facts(&self) {
        // What is there already is not read again.
        self.harvest_facts();
        self.harvest_tags();
        let state = self.state.borrow();
        let Some(state) = state.as_ref() else {
            return;
        };
        for side in [LEFT, RIGHT] {
            let tab = state.panes()[side].active_tab();
            let shows = state.layout().shows(side, state.active());
            if shows && !state.is_being_ejected(tab.location()) {
                self.facts.follow(side, tab);
            } else {
                self.facts.let_go(side);
            }
        }
        let id = self.id;
        self.facts.files.harvest(FACTS_HARVEST, move || {
            with(id, Controller::harvest_facts);
        });
        self.facts.tags.harvest(TAGS_HARVEST, move || {
            with(id, Controller::harvest_tags);
        });
    }

    /// Gives the tabs what was read of their files.
    fn harvest_facts(&self) {
        for side in [LEFT, RIGHT] {
            if let Some((generation, told)) = self.facts.files.take_ready(side) {
                self.update(|state| state.files_told(generation, told));
            }
        }
    }

    /// Gives the tabs the tags of their items.
    fn harvest_tags(&self) {
        for side in [LEFT, RIGHT] {
            if let Some((generation, told)) = self.facts.tags.take_ready(side) {
                self.update(|state| state.items_tagged(generation, told));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Instant;

    use rf_core::{Entry, EntryKind};

    use super::super::testkit::Bench;
    use super::*;
    use crate::state::Column;

    /// A picture of `width` pixels, which is a file of its own length.
    fn picture(folder: &Path, name: &str, width: u8) -> Entry {
        let mut bytes = b"GIF89a".to_vec();
        bytes.extend([width, 0, 9, 0, 0, 0, 0]);
        std::fs::write(folder.join(name), &bytes).expect("a file");
        let mut entry = Entry::new(name, EntryKind::File);
        entry.size = 13;
        entry
    }

    /// Lets the timers run until `done`, for as long as a slow computer may take.
    fn until(bench: &Bench, what: &str, done: impl Fn(&Bench) -> bool) {
        let since = Instant::now();
        while !done(bench) {
            assert!(since.elapsed() < Duration::from_secs(20), "{what}");
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn sizes(bench: &Bench) -> Vec<(String, String)> {
        use slint::Model;
        let rows = bench.window.get_left_pane().rows;
        rows.iter()
            .map(|row| (row.name.into(), row.dimensions.into()))
            .collect()
    }

    fn pair(name: &str, size: &str) -> (String, String) {
        (name.to_owned(), size.to_owned())
    }

    #[test]
    fn a_column_reads_the_files_and_an_order_waits_for_them() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a folder");
        let folder = dir.path().join("그림");
        std::fs::create_dir(&folder).expect("a folder");
        let entries = [
            picture(&folder, "a.gif", 30),
            picture(&folder, "b.gif", 10),
            picture(&folder, "c.gif", 20),
        ];
        let bench = Bench::new(dir.path(), &folder, dir.path(), &entries, (1200.0, 800.0));
        let reads = |bench: &Bench| bench.controller().facts.files.is_reading();
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(500));
        assert!(!reads(&bench), "nobody asked");
        let none = [pair("a.gif", ""), pair("b.gif", ""), pair("c.gif", "")];
        assert_eq!(sizes(&bench), none);

        bench
            .controller()
            .update(|state| state.toggle_column(LEFT, Column::Dimensions));
        until(&bench, "the column fills", |bench| {
            sizes(bench)[2].1 == "20 × 9"
        });
        assert_eq!(
            sizes(&bench),
            [
                pair("a.gif", "30 × 9"),
                pair("b.gif", "10 × 9"),
                pair("c.gif", "20 × 9")
            ]
        );
        until(&bench, "nothing is left to read", |bench| !reads(bench));
        assert!(!bench.controller().facts.files.harvest.running());

        // Sorted by it, it is there at once.
        bench
            .window
            .invoke_sort(0, Column::Dimensions.number(), false);
        assert_eq!(sizes(&bench)[0], pair("b.gif", "10 × 9"));
        bench.finish();
    }

    #[test]
    fn leaving_the_folder_stops_the_reading() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a folder");
        let (folder, other) = (dir.path().join("그림"), dir.path().join("빈 폴더"));
        for folder in [&folder, &other] {
            std::fs::create_dir(folder).expect("a folder");
        }
        let entries = [picture(&folder, "a.gif", 30), picture(&folder, "b.gif", 10)];
        let bench = Bench::new(dir.path(), &folder, dir.path(), &entries, (1200.0, 800.0));
        let reads = |bench: &Bench| bench.controller().facts.files.is_reading();
        bench
            .window
            .invoke_sort(0, Column::Dimensions.number(), false);
        i_slint_backend_testing::mock_elapsed_time(FACTS_BATCH);
        assert!(reads(&bench), "the order waits for the files");
        // Whatever was read by now, nobody takes it.
        let other = rf_core::VPath::local(&other).expect("a path");
        bench.controller().update(|state| state.go_to(other));
        i_slint_backend_testing::mock_elapsed_time(FACTS_BATCH);
        assert!(!reads(&bench));
        assert!(!bench.controller().facts.files.harvest.running());
        bench.finish();
    }

    /// The colors and the words of the tags of each row on the left.
    fn dots(bench: &Bench) -> Vec<(i32, String)> {
        use slint::Model;
        let rows = bench.window.get_left_pane().rows;
        rows.iter().map(|row| (row.dots, row.tags.into())).collect()
    }

    #[test]
    fn the_tags_of_the_rows_show_and_follow_a_change() {
        use rf_core::{Facts, Tag, TagColor};
        use std::collections::HashMap;
        use std::sync::Mutex;

        use rf_vfs::Change;

        use crate::loader::LoadEvent;

        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a folder");
        let entries = ["a.txt", "b.txt"].map(|name| Entry::new(name, EntryKind::File));
        let bench = Bench::new(
            dir.path(),
            dir.path(),
            dir.path(),
            &entries,
            (1200.0, 800.0),
        );
        let given: Arc<Mutex<HashMap<String, Vec<Tag>>>> = Arc::default();
        let give = |name: &str, tags: &[(&str, TagColor)]| {
            let tags = tags.iter().map(|(name, color)| Tag {
                name: (*name).into(),
                color: *color,
            });
            let mut given = given.lock().expect("the tags");
            given.insert(name.to_owned(), tags.collect());
        };
        give(
            "b.txt",
            &[("빨강", TagColor::Red), ("여행", TagColor::None)],
        );
        let read = Arc::clone(&given);
        *bench.controller().facts.tags.read.borrow_mut() = Some(Arc::new(move |path, _| {
            let name = path.file_name().expect("a name").to_string_lossy();
            let tags = read.lock().expect("the tags").get(&*name).cloned();
            Facts {
                tags: tags.unwrap_or_default().into(),
                ..Facts::default()
            }
        }));
        bench.controller().schedule_facts();
        let none = || (0, String::new());
        until(&bench, "the tags show", |bench| dots(bench)[1].0 != 0);
        assert_eq!(dots(&bench), [none(), (6, "태그: 빨강, 여행".to_owned())]);
        let is_idle = |bench: &Bench| {
            let tags = &bench.controller().facts.tags;
            !tags.is_reading() && !tags.harvest.running()
        };
        until(&bench, "nothing is left to read", is_idle);

        // The system tells of a change that left the size and the time as they were.
        give("a.txt", &[("일", TagColor::Blue), ("집", TagColor::Gray)]);
        bench.controller().update(|state| {
            let generation = state.panes()[LEFT].active_tab().generation();
            let changes = vec![Change::Upsert(entries[0].clone())];
            state.loaded(LoadEvent::Changes {
                generation,
                changes,
            })
        });
        until(&bench, "the new tags show", |bench| dots(bench)[0].0 != 0);
        assert_eq!(dots(&bench)[0], (4 + 8, "태그: 일, 집".to_owned()));
        until(&bench, "nothing is left to read", is_idle);
        bench.finish();
    }
}
