//! 디스크 사용량 from the state's side: what its window counts, and an item of it in a pane
//! ([`crate::usage`] is the window's own state).

use rf_core::VPath;

use super::compare::is_on_a_disk;
use super::{AppState, Effect};
use crate::path_key::path_key;
use crate::places::PlaceKind;
use crate::usage::Subject;

impl AppState {
    /// What the window counts when it is asked for `folder`. `None` when that is on no disk, which the
    /// notice says ([`usage_only_disks`](crate::words::usage_only_disks)).
    pub fn usage_of(&self, folder: &VPath) -> Option<Subject> {
        let key = path_key(folder);
        let drive = self
            .places
            .iter()
            .any(|place| place.kind == PlaceKind::Drive && path_key(&place.path) == key);
        is_on_a_disk(folder).then(|| Subject {
            folder: folder.clone(),
            drive,
        })
    }

    /// [`AppState::usage_of`] the folder that the active pane shows.
    pub fn usage_here(&self) -> Option<Subject> {
        self.usage_of(self.tab(self.active).location())
    }

    /// The active pane shows the item at `path`: a drive itself, which is in no folder, with what is in it.
    pub fn show_used(&mut self, path: &VPath) -> Vec<Effect> {
        if path.parent().is_some() {
            return self.show_dup(path);
        }
        if self.quitting || self.modal.is_some() {
            return Vec::new();
        }
        let mut effects = self.wake_folders();
        effects.extend(self.go_to(path.clone()));
        effects
    }
}
