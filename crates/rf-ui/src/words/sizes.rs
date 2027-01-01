//! The words of how large the folders of a list are (META-06).

use super::usage::{usage_size, usage_size_spoken};
use crate::i18n::{count, t, t_static};
use crate::pane::SizeCell;

/// What the size column shows for a folder: `1.2 GB`, `1.2 GB+` when not all of it was counted, and that
/// something is under way while nothing is known.
pub fn folder_size(cell: &SizeCell) -> String {
    match cell {
        SizeCell::Counting(None) => "…".to_owned(),
        SizeCell::Counting(Some(sum)) | SizeCell::Counted { sum, .. } => usage_size(sum),
    }
}

/// The same for a screen reader, which does not see that an old size is dim.
pub fn folder_size_spoken(cell: &SizeCell) -> String {
    let (key, sum) = match cell {
        SizeCell::Counting(None) => return t_static("folder-size-counting").to_owned(),
        SizeCell::Counting(Some(sum)) | SizeCell::Counted { sum, stale: true } => {
            ("folder-size-before", sum)
        }
        SizeCell::Counted { sum, stale: false } => ("folder-size-spoken", sum),
    };
    t(key, &[("size", usage_size_spoken(sum).into())])
}

/// How many of the folders of a list were counted (`done`), at the end of its status line.
pub fn folders_counting(done: usize, of: usize) -> String {
    t(
        "status-counting",
        &[("done", count(done)), ("of", count(of))],
    )
}
