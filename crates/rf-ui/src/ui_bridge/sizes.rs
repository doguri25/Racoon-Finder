//! How large the items of a list are, as its rows show it (META-06): the sizes of the folders, which come
//! in by and by, and how large each item is beside the largest, as a bar below its size or as the trail of a
//! theme of light.
//!
//! The bars and the trails of folders come once nothing more is to come in ([`Tab::is_weighed`]), so that
//! they do not change all the time. The trails of files do not wait, as they did not before folders were
//! counted. A list has bars or trails, never both.

use std::cell::{Cell, RefCell};

use rf_core::{Entry, EntryKind};

use crate::pane::{Row, SizeCell, Sums, Tab};
use crate::words;

use super::{FileRow, FileRows};

/// What [`FileRows`] knows of the sizes.
#[derive(Default)]
pub(super) struct RowSizes {
    sums: RefCell<Sums>,
    /// How many times a cell had become another one when the list was told of it last.
    told: Cell<u64>,
    /// What the bars are drawn by, and whether they may show.
    weighed: Cell<(u64, bool)>,
    /// The list was not told of these yet.
    is_new: Cell<bool>,
    /// The size of the largest item of the rows.
    largest: Cell<u64>,
    /// The rows show bars, and no trails.
    bars: Cell<bool>,
}

impl RowSizes {
    /// Sees what the largest of `rows` is; whether that is another than it was.
    pub(super) fn measure<'a>(&self, rows: impl Iterator<Item = &'a Row> + Clone) -> bool {
        let files = rows.clone().filter(|row| row.kind == EntryKind::File);
        let file = files.map(|row| row.size).max().unwrap_or_default();
        let largest = file.max(self.sums.borrow().largest(rows));
        self.largest.replace(largest) != largest
    }

    /// How large `entry` is beside the largest item, 0 to 1: 0 for an empty one and for what nothing is
    /// known of.
    fn part_of(&self, entry: &Entry) -> f32 {
        let size = match entry.kind {
            EntryKind::File => Some(entry.size),
            EntryKind::Dir => self.sums.borrow().weight(entry),
            EntryKind::Symlink | EntryKind::Other => None,
        };
        match (size, self.largest.get()) {
            (None, _) | (_, 0) => 0.0,
            #[expect(clippy::cast_precision_loss, reason = "a line of a thousand pixels")]
            (Some(size), largest) => (size as f32 / largest as f32).min(1.0),
        }
    }

    /// Writes into `row`, that of `entry`, how large it is: what a folder holds, and the bar or the trail.
    pub(super) fn tell(&self, row: &mut FileRow, entry: &Entry) {
        if entry.kind == EntryKind::Dir
            && let Some(cell) = self.sums.borrow().of(entry)
        {
            row.size = words::folder_size(&cell).into();
            row.size_spoken = words::folder_size_spoken(&cell).into();
            row.size_stale = match cell {
                SizeCell::Counting(before) => before.is_some(),
                SizeCell::Counted { stale, .. } => stale,
            };
        }
        let part = self.part_of(entry);
        if !self.bars.get() {
            // By the cube root, so that one a thousand times smaller still has a tenth.
            row.share = part.cbrt();
        } else if self.weighed.get().1 {
            row.part = part;
        }
    }
}

impl FileRows {
    /// From now on the rows show the sizes `tab` knows of its folders. Once they are those of its list,
    /// [`FileRows::tell_sizes`] tells it.
    pub(super) fn follow_sizes(&self, tab: &Tab) {
        let sizes = &self.sizes;
        let is_same = *sizes.sums.borrow() == *tab.sums();
        if !is_same {
            *sizes.sums.borrow_mut() = tab.sums().clone();
        }
        let weighed = (tab.sums().weighed(), tab.is_weighed());
        if sizes.weighed.replace(weighed) != weighed || !is_same {
            sizes.is_new.set(true);
        }
    }

    /// Tells the list of the rows on screen whose size, bar or trail became another one since the last call.
    pub(super) fn tell_sizes(&self) {
        let sizes = &self.sizes;
        let sums = sizes.sums.borrow().clone();
        let times = sums.times();
        let before = sizes.told.replace(times);
        if sizes.is_new.take() {
            let rows = self.rows.borrow();
            sizes.measure(rows.iter().map(|row| &row.entry));
            drop(rows);
            self.tell_near(|_| true);
        } else if before != times {
            self.tell_near(|entry| sums.is_newer(entry, before));
        }
    }

    /// The items show how large they are as bars (`shown`), or as trails where the theme has them.
    pub(super) fn show_bars(&self, shown: bool) {
        if self.sizes.bars.replace(shown) != shown {
            self.tell_near(|_| true);
        }
    }
}
