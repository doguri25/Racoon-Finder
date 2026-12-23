//! What the copying of one file tells the job it is part of.

use rf_core::VPath;

use super::Ctx;
use super::shortcuts::Shortcuts;
use crate::spec::Partial;

/// Whoever hears how the content of a file goes by, and may stop it: the job itself, or a hand that
/// copies a file for it (`hands`).
pub(super) trait Desk {
    /// Waits while the job is paused; fails with `Error::Cancelled` once it is cancelled.
    fn check(&self) -> rf_core::Result<()>;

    /// Counts `n` more bytes of `source` as copied. `first_of_large` is said of the first ones of a
    /// file that is larger than one chunk.
    fn count(&mut self, n: u64, source: &VPath, first_of_large: bool);

    /// Takes a note of how far a large file is, for a later run to go on from.
    fn note_partial(&mut self, partial: &Partial);

    /// Whether the job was cancelled to go on another time.
    fn is_cut_off(&self) -> bool;

    /// What the job knows of where there are ways to copy a file without reading it.
    fn shortcuts(&self) -> &Shortcuts;
}

impl Desk for Ctx<'_> {
    fn check(&self) -> rf_core::Result<()> {
        Ctx::check(self)
    }

    fn count(&mut self, n: u64, source: &VPath, first_of_large: bool) {
        self.add_bytes(n, source, first_of_large);
    }

    fn note_partial(&mut self, partial: &Partial) {
        Ctx::note_partial(self, partial);
    }

    fn is_cut_off(&self) -> bool {
        self.env.control.is_cut_off()
    }

    fn shortcuts(&self) -> &Shortcuts {
        &self.shortcuts
    }
}
