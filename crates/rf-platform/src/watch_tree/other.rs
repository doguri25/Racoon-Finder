//! No watch over a tree: see the module above.

use std::io;
use std::path::{Path, PathBuf};

use super::{Tell, TreeMark};

/// There is none.
pub(super) enum Watch {}

pub(super) fn start(
    _root: &Path,
    _leave_out: Vec<PathBuf>,
    _since: Option<TreeMark>,
    _tell: Tell,
) -> io::Result<Watch> {
    Err(io::ErrorKind::Unsupported.into())
}
