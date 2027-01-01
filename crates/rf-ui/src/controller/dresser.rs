//! The worker that makes the table of what very many rows of a list wear ([`Effect::Dress`]): a [`Newest`]
//! worker with a slot for each tab, as that of the sorts. Labels given one after another queue no tables that
//! nobody waits for. One that panics, or that no thread can be started for, comes back failed
//! (`AppState::dress_failed`).
//!
//! [`Effect::Dress`]: crate::state::Effect::Dress

use std::time::Duration;

use super::newest::{Job, Newest, Outcome};
use crate::pane::{DressRequest, Dressed};

impl Job for DressRequest {
    /// The generation of the tab's list, and the content of the store that the table is made of.
    type Ticket = (u64, u64);

    fn slot(&self) -> u64 {
        self.tab
    }

    fn ticket(&self) -> (u64, u64) {
        (self.generation, self.serial())
    }
}

/// The worker of the tables.
pub type Dresser = Newest<DressRequest, Dressed>;

/// A worker that gives what becomes of each table to `deliver`.
pub fn dresser(deliver: impl Fn(Outcome<(u64, u64), Dressed>) + Send + Sync + 'static) -> Dresser {
    Newest::new(
        "rf-ui-dress",
        Duration::ZERO,
        |request: DressRequest, _| Some(request.run()),
        deliver,
    )
}
