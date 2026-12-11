//! A newer version in the window (PRD 4.3): its window. A child of [`state`](super), so these
//! methods see the fields of [`AppState`]. The check itself is the app's, not a window's
//! (`controller::update`): what it found comes to the window that is active then
//! ([`AppState::new_version_found`]).
//!
//! The window of a newer version ([`Confirm::new_version`]) has two answers:
//!
//! - 내려받기 페이지 opens the release's page in the browser ([`UpdateWork::OpenPage`]);
//! - 나중에 (and Esc) closes it.

use super::{AppState, Effect};
use crate::dialogs::{Confirm, Modal};
use crate::update::NewVersion;

/// What the window asks of the update's workers ([`Effect::Update`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateWork {
    /// Open the release's page (`https://github.com/…/releases/tag/…`) in the browser, on a
    /// worker thread; a failure shows as a notice.
    OpenPage(String),
}

impl AppState {
    /// A check found a newer version, `new`: its window shows, after any that shows now. Nothing
    /// as the app ends.
    pub fn new_version_found(&mut self, new: NewVersion) -> Vec<Effect> {
        self.open(Modal::Confirm(Confirm::new_version(new)));
        Vec::new()
    }
}
