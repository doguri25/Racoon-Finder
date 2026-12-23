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

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::Duration;

use rf_vfs::Vfs;
use slint::TimerMode;

use super::{Controller, with};
use crate::facts::{FactsPool, ReadFacts, read_facts};
use crate::pane::{Row, Tab};
use crate::state::{LEFT, RIGHT, ViewMode};

/// How long the controller gathers the changes of what shows before it asks the pools.
pub const FACTS_BATCH: Duration = Duration::from_millis(100);
/// How often it takes what the pools read while they work.
pub const FACTS_HARVEST: Duration = Duration::from_millis(200);
/// The rows a pane is taken to show before its list has told which ones it does.
const FIRST_SCREEN: usize = 64;

/// What the controller reads the files of the lists with.
pub(super) struct FactsReader {
    read: ReadFacts,
    /// What is read for each pane.
    panes: [RefCell<Option<Reading>>; 2],
    /// The first and the last row each pane's 자세히 shows, as it last told.
    ranges: [Cell<Option<(usize, usize)>>; 2],
    batch: slint::Timer,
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

impl FactsReader {
    pub(super) fn new() -> FactsReader {
        let vfs = Vfs::with_local();
        FactsReader {
            read: Arc::new(move |path, cancel| read_facts(&vfs, path, cancel)),
            panes: [RefCell::new(None), RefCell::new(None)],
            ranges: [Cell::new(None), Cell::new(None)],
            batch: slint::Timer::default(),
            harvest: slint::Timer::default(),
        }
    }

    /// The 자세히 of pane `side` shows the rows `first..=last` now (the empty range: none).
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
        let number = tab.reading_number();
        let mut reading = self.panes[side].borrow_mut();
        if sight.is_empty() && number == 0 {
            *reading = None;
            return;
        }
        if reading
            .as_ref()
            .is_some_and(|reading| reading.generation != tab.generation())
        {
            *reading = None;
        }
        let reading = reading.get_or_insert_with(|| Reading {
            generation: tab.generation(),
            pool: FactsPool::new(tab.paths(), &self.read),
            sight: Vec::new(),
            number: 0,
        });
        if reading.sight != sight {
            reading.pool.sight(sight.clone());
            reading.sight = sight;
        }
        if reading.number != number {
            reading.pool.rest(tab.to_read());
            reading.number = number;
        }
    }
}

impl std::fmt::Debug for FactsReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reads = |side: usize| self.panes[side].borrow().is_some();
        f.debug_struct("FactsReader")
            .field("left", &reads(LEFT))
            .field("right", &reads(RIGHT))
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
        let state = self.state.borrow();
        let Some(state) = state.as_ref() else {
            return;
        };
        for side in [LEFT, RIGHT] {
            if state.layout().shows(side, state.active()) {
                self.facts.follow(side, state.panes()[side].active_tab());
            } else {
                self.facts.panes[side].take();
            }
        }
        let reads = self.facts.panes.iter().any(|pane| pane.borrow().is_some());
        let harvest = &self.facts.harvest;
        if !reads {
            harvest.stop();
        } else if !harvest.running() {
            let id = self.id;
            harvest.start(TimerMode::Repeated, FACTS_HARVEST, move || {
                with(id, Controller::harvest_facts);
            });
        }
    }

    /// Gives the tabs what was read of their files.
    fn harvest_facts(&self) {
        for side in [LEFT, RIGHT] {
            let ready = self.facts.panes[side]
                .borrow()
                .as_ref()
                .map(|reading| (reading.generation, reading.pool.take_ready()));
            if let Some((generation, told)) = ready
                && !told.is_empty()
            {
                self.update(|state| state.files_told(generation, told));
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
        let reads = |bench: &Bench| {
            let panes = &bench.controller().facts.panes;
            panes.iter().any(|pane| pane.borrow().is_some())
        };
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
        assert!(!bench.controller().facts.harvest.running());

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
        let reads = |bench: &Bench| bench.controller().facts.panes[LEFT].borrow().is_some();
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
        assert!(!bench.controller().facts.harvest.running());
        bench.finish();
    }
}
