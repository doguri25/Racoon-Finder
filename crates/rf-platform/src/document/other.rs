//! Linux: no program of the system shows documents.

use std::path::Path;

use super::{Handler, Trust};
use crate::thumbs::ThumbOutcome;

pub(super) const DRAWS_PAGES: bool = false;
pub(super) const HAS_HANDLERS: bool = false;

pub(super) fn handler_of(_extension: &str) -> Option<Handler> {
    None
}

pub(super) fn trust_of(_path: &Path) -> Trust {
    Trust::Trusted
}

pub(super) fn first_page(_path: &Path, _side: u32) -> ThumbOutcome {
    ThumbOutcome::None
}
