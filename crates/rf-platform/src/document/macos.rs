//! macOS: Quick Look draws the first page, as it draws thumbnails, only larger.

use std::path::Path;

use super::{Handler, Trust};
use crate::thumbs::{ThumbOutcome, os_thumbnail};

pub(super) const DRAWS_PAGES: bool = true;
pub(super) const HAS_HANDLERS: bool = false;

pub(super) fn handler_of(_extension: &str) -> Option<Handler> {
    None
}

/// Quick Look reads the file in a sandbox of its own, whoever sent it.
pub(super) fn trust_of(_path: &Path) -> Trust {
    Trust::Trusted
}

pub(super) fn first_page(path: &Path, side: u32) -> ThumbOutcome {
    os_thumbnail(path, side)
}
