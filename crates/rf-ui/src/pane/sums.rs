//! How large the folders of a list are, for the column of the sizes and for an order by it.

use rf_core::Entry;

use crate::counting::Sum;

/// What the size column has for a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    /// It is being counted: what was found by now.
    Counting(Option<Sum>),
    /// It was counted. What is `stale` has changed since, and is counted again.
    Counted { sum: Sum, stale: bool },
}

/// The sizes of the folders of a list, by the names of its rows. Nothing is counted for a list yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sums {}

impl Sums {
    /// What is known of the folder of the row `entry`; `None` for one that was not counted, and for a file.
    pub fn of(&self, _entry: &Entry) -> Option<Cell> {
        None
    }

    /// How many of how many folders were counted, while the list waits for them.
    pub fn progress(&self) -> Option<(usize, usize)> {
        None
    }
}
